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
    collect_files_under, env_path, estimated_latency_ms, file_mtime, file_name_str, first_timestamp,
    for_each_jsonl_bytes, for_each_sqlite_row, has_ext, is_non_empty_regular_file,
    is_regular_dir, opt_u64, par_map, record_sample, sanitize_model_name, sqlite_table_exists,
    with_sqlite_readonly, FileDelta, UsageCounter, MAX_MODEL_NAME_CHARS,
};

type CoveredStepsCacheEntry = ((u64, u128), Arc<BTreeSet<u64>>);
static COVERED_STEPS_CACHE: LazyLock<Mutex<HashMap<PathBuf, CoveredStepsCacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = [
        ".gemini/antigravity", ".gemini/antigravity-cli", ".gemini/antigravity-cli-cpa", ".gemini/antigravity-ide",
        ".gemini/antigravity-acp", ".gemini/antigravity-backup",
    ].into_iter().map(|s| home.join(s)).collect();
    let t3_home = env_path("T3CODE_HOME").unwrap_or_else(|| home.join(".t3"));
    for sub in ["userdata", "dev"] {
        if let Ok(entries) = fs::read_dir(t3_home.join(sub).join("providers/antigravity")) {
            roots.extend(entries.flatten().map(|e| e.path().join("antigravity-acp")).filter(|p| is_regular_dir(p)));
        }
    }
    // Orca runs each Antigravity chat with its own app data dir under Electron userData.
    let orca_data = [
        Some(home.join("Library/Application Support/orca")),
        Some(env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("orca")),
        env_path("APPDATA").map(|p| p.join("orca")),
    ];
    for data in orca_data.into_iter().flatten() {
        if let Ok(entries) = fs::read_dir(data.join("agy-sessions")) {
            roots.extend(entries.flatten().map(|e| e.path()).filter(|p| is_regular_dir(p)));
        }
    }
    let mut sessions_by_id: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for root in roots.into_iter().filter(|r| is_regular_dir(r)) {
        let brain = root.join("brain");
        if !is_regular_dir(&brain) { continue; }
        let Ok(entries) = fs::read_dir(&brain) else { continue };
        for session_dir in entries.flatten().map(|e| e.path()).filter(|p| is_regular_dir(p)) {
            let Some(id) = file_name_str(&session_dir).map(str::to_string) else { continue };
            let logs = session_dir.join(".system_generated/logs");
            if is_regular_dir(&logs) { sessions_by_id.entry(id).or_default().push(logs); }
        }
    }
    let groups: Vec<Vec<PathBuf>> = sessions_by_id.into_values().collect();
    let mut files: Vec<PathBuf> = par_map(&groups, 4, |dirs| select_canonical_session_files(dirs))
        .into_iter().flatten().flatten().collect();
    let legacy = home.join(".antigravity-ide/logs");
    if is_regular_dir(&legacy) { collect_files_under(&legacy, &mut files, &|p| has_ext(p, "jsonl")); }
    files
}

fn select_canonical_session_files(log_dirs: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let mut candidates: Vec<(u8, Vec<PathBuf>)> = Vec::new();
    for logs in log_dirs {
        for (rank, name) in [(4u8, "transcript.jsonl"), (3, "transcript_full.jsonl")] {
            let p = logs.join(name);
            if is_non_empty_regular_file(&p) { candidates.push((rank, vec![p])); }
        }
        for (rank, sub) in [(2u8, "chunks/transcript"), (1, "chunks/transcript_full")] {
            let dir = logs.join(sub);
            if !is_regular_dir(&dir) { continue; }
            let mut chunks: Vec<PathBuf> = fs::read_dir(&dir).into_iter().flatten().flatten()
                .map(|e| e.path()).filter(|p| is_non_empty_regular_file(p) && has_ext(p, "jsonl")).collect();
            chunks.sort();
            if !chunks.is_empty() { candidates.push((rank, chunks)); }
        }
    }
    if candidates.len() <= 1 { return candidates.into_iter().next().map(|(_, p)| p); }
    candidates.into_iter().max_by_key(|(rank, paths)| {
        let count = if paths.len() == 1 {
            covered_steps(&paths[0]).map_or(0, |s| s.len())
        } else {
            paths.iter().filter_map(|p| covered_steps(p)).flat_map(|s| s.iter().copied().collect::<Vec<_>>()).collect::<BTreeSet<_>>().len()
        };
        (count, *rank)
    }).map(|(_, p)| p)
}

pub(crate) fn session_root(path: &Path) -> Option<(PathBuf, String)> {
    let brain = path.ancestors().find(|c| file_name_str(c).is_some_and(|n| n.eq_ignore_ascii_case("brain")))?;
    let session = path.strip_prefix(brain).ok()?.components().next()?.as_os_str().to_string_lossy().to_string();
    Some((brain.parent()?.to_path_buf(), session))
}

pub(crate) fn session_id(path: &Path) -> Option<String> { session_root(path).map(|(_, s)| s) }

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

#[derive(Deserialize)]
struct AgyRow {
    #[serde(rename = "type", default)] kind: Option<String>,
    #[serde(default)] status: Option<String>,
    #[serde(default)] source: Option<String>,
    #[serde(default)] step_index: Option<u64>,
    #[serde(default)] model: Option<String>,
    #[serde(default)] content: Option<String>,
    #[serde(default)] usage: Option<AgyTokens>,
    #[serde(rename = "usageMetadata", default)] usage_metadata: Option<AgyTokens>,
    #[serde(flatten)] top_tokens: AgyTokens,
    #[serde(default)] timestamp: Option<Value>,
    #[serde(default)] time: Option<Value>,
    #[serde(default)] created_at: Option<Value>,
    #[serde(rename = "createdAt", default)] created_at_camel: Option<Value>,
    #[serde(default)] date: Option<Value>,
}

impl AgyRow {
    fn is_countable(&self) -> bool {
        self.kind.as_deref().is_none_or(|t| t == "PLANNER_RESPONSE") && self.status.as_deref().is_none_or(|s| s == "DONE")
    }
    fn extract_tokens(&self) -> Option<UsageCounter> {
        let t = self.usage.as_ref().or(self.usage_metadata.as_ref()).unwrap_or(&self.top_tokens);
        UsageCounter::new(opt_u64(t.input_tokens), opt_u64(t.output_tokens), opt_u64(t.cache_read_tokens), opt_u64(t.cache_write_tokens), 0)
    }
    fn extract_settings_model_event(&self) -> Option<Option<String>> {
        let is_user = self.kind.as_deref() == Some("USER_INPUT")
            || self.source.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("USER_EXPLICIT"));
        is_user.then(|| extract_settings_model_event_from_content(self.content.as_deref()?)).flatten()
    }
}

/// Cached `(len, mtime_ns)` lookup of completed countable step indices in a transcript file.
pub(crate) fn covered_steps(path: &Path) -> Option<Arc<BTreeSet<u64>>> {
    let meta = fs::metadata(path).ok()?;
    let stamp = (meta.len(), meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()));
    if let Ok(cache) = COVERED_STEPS_CACHE.lock() {
        if let Some((cs, steps)) = cache.get(path) {
            if *cs == stamp { return Some(Arc::clone(steps)); }
        }
    }
    let mut steps = BTreeSet::new();
    for_each_jsonl_bytes(path, &[b"PLANNER_RESPONSE", b"input_tokens", b"inputTokens"], |_, bytes| {
        if let Ok(row) = serde_json::from_slice::<AgyRow>(bytes) {
            if row.is_countable() && row.extract_tokens().is_some() {
                if let Some(step) = row.step_index { steps.insert(step); }
            }
        }
    }).ok()?;
    let arc = Arc::new(steps);
    if let Ok(mut cache) = COVERED_STEPS_CACHE.lock() {
        if cache.len() >= 4096 { cache.clear(); }
        cache.insert(path.to_path_buf(), (stamp, Arc::clone(&arc)));
    }
    Some(arc)
}

pub(super) fn model_id_of(display: &str) -> String {
    let trimmed = display.trim();
    if trimmed.is_empty() { return String::new(); }
    let lowered = trimmed.to_ascii_lowercase();
    match lowered.as_str() {
        "gemini 3.8 flash (dynamic)" | "gemini 3.8 flash (tiered)" => return "gemini-3.8-flash-tiered".to_string(),
        "gemini 3.8 flash lite" => return "gemini-3.5-flash-lite".to_string(),
        "gemini 3.1 pro" => return "gemini-3.1-pro-preview".to_string(),
        _ => {}
    }
    if !trimmed.contains(' ') { return sanitize_model_name(trimmed); }
    let slug = lowered.replace(" (", "-").replace(['(', ')'], "").split_whitespace().collect::<Vec<_>>().join("-");
    sanitize_model_name(&if slug.starts_with("claude-") && slug.contains('.') { slug.replace('.', "-") } else { slug })
}

fn orchestrator_base_model(model: &str) -> Option<&'static str> {
    match model_id_of(model).to_ascii_lowercase().as_str() {
        "orchestrator" | "orchestrator-carbon" | "gemini-pro-orchestrator" => Some("gemini-4-carbon"),
        "orchestrator-argon" | "gemini-pro-orchestrator-argon" | "gemini-pro-orchestrator-g1-pro" => Some("gemini-4-argon"),
        "orchestrator-neon" | "gemini-pro-orchestrator-neon" => Some("gemini-4-neon"),
        _ => None,
    }
}

fn is_orchestrator_worker(model: &str) -> bool { model_id_of(model).eq_ignore_ascii_case("gemini-flash-worker-agy") }

fn is_unresolved_worker_target(model: &str) -> bool {
    let id = model_id_of(model);
    id.is_empty() || id.eq_ignore_ascii_case("unknown") || orchestrator_base_model(&id).is_some() || is_orchestrator_worker(&id) || id == "gemini-flash"
}

fn is_internal_model_enum(value: &str) -> bool {
    value.strip_prefix("MODEL_").is_some_and(|rest| {
        !rest.is_empty()
            && rest.bytes().any(|b| b.is_ascii_uppercase())
            && rest.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    })
}

pub(super) fn is_valid_model_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_MODEL_NAME_CHARS
        && !matches!(value.to_ascii_lowercase().as_str(), "none" | "unknown")
        && !is_internal_model_enum(value)
        && value.chars().any(|c| c.is_ascii_alphabetic())
        && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '@'))
}

pub(super) fn parse_model_label(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || matches!(trimmed.to_ascii_lowercase().as_str(), "none" | "unknown" | "unknown model") {
        return None;
    }
    if trimmed.contains(' ') {
        let id = model_id_of(trimmed);
        return is_valid_model_id(&id).then_some(id);
    }
    is_valid_model_id(trimmed).then(|| sanitize_model_name(trimmed))
}

fn extract_settings_model_event_from_content(content: &str) -> Option<Option<String>> {
    let scope = if let Some((_, tail)) = content.rsplit_once("<USER_SETTINGS_CHANGE>") {
        tail.split_once("</USER_SETTINGS_CHANGE>").map_or(tail, |(b, _)| b)
    } else if !content.contains("<USER_REQUEST>") {
        content
    } else {
        return None;
    };
    let marker = "changed setting `Model Selection` ";
    let line = scope[scope.rfind(marker)? + marker.len()..].lines().next()?;
    let clause = line.split_once(". ").map_or(line, |(h, _)| h).trim().trim_end_matches('.').trim();
    let label = if let Some(rest) = clause.strip_prefix("to ") {
        rest
    } else if clause == "to" {
        ""
    } else if clause.starts_with("from ") {
        if let Some((_, tail)) = clause.rsplit_once(" to ") {
            tail
        } else if clause.ends_with(" to") {
            ""
        } else {
            return None;
        }
    } else {
        return None;
    };
    Some(parse_model_label(label))
}

fn sibling_settings_model(path: &Path) -> Option<String> {
    let mut logs_dir = path.parent()?;
    while file_name_str(logs_dir).is_some_and(|n| n.eq_ignore_ascii_case("chunks") || n.eq_ignore_ascii_case("transcript") || n.eq_ignore_ascii_case("transcript_full")) {
        logs_dir = logs_dir.parent()?;
    }
    if !file_name_str(logs_dir).is_some_and(|n| n.eq_ignore_ascii_case("logs")) { return None; }
    for name in ["transcript.jsonl", "transcript_full.jsonl"] {
        let sibling = logs_dir.join(name);
        if !sibling.is_file() || sibling == path { continue; }
        let mut found = None;
        let _ = for_each_jsonl_bytes(&sibling, &[b"Model Selection"], |_, bytes| {
            if found.is_none() {
                if let Ok(row) = serde_json::from_slice::<AgyRow>(bytes) {
                    found = row.extract_settings_model_event().flatten();
                }
            }
        });
        if found.is_some() { return found; }
    }
    None
}

// ---------------------------------------------------------------------------
// Native conversations/<id>.db protobuf decoding
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct NativeModelIndex {
    exact_by_step: HashMap<u64, String>,
    range_by_step: BTreeMap<u64, String>,
    default: Option<String>,
    timing_by_step: HashMap<u64, u64>,
}

impl NativeModelIndex {
    fn model_for_step(&self, step: Option<u64>) -> Option<&str> {
        if let Some(s) = step {
            if let Some(m) = self.exact_by_step.get(&s) { return Some(m); }
            if let Some((_, m)) = self.range_by_step.range(..=s).next_back().or_else(|| self.range_by_step.iter().next()) {
                return Some(m);
            }
        }
        self.default.as_deref()
    }

    fn timing_for_step(&self, step: Option<u64>) -> Option<u64> {
        self.timing_by_step.get(&step?).copied()
    }
}

fn load_native_model_index(path: &Path) -> Option<NativeModelIndex> {
    let db = session_database(path)?;
    is_non_empty_regular_file(&db).then(|| with_sqlite_readonly(&db, "cpa-agy-model", read_native_database).ok().flatten()).flatten()
}

fn read_native_database(conn: &Connection) -> Result<Option<NativeModelIndex>, ()> {
    if !sqlite_table_exists(conn, "gen_metadata") { return Ok(None); }
    let (mut gen_models, mut gen_timings, mut range_by_step, mut counts) =
        (HashMap::new(), HashMap::new(), BTreeMap::new(), BTreeMap::<String, u64>::new());
    for_each_sqlite_row(
        conn, "SELECT idx, data FROM gen_metadata ORDER BY idx",
        |r| Ok((r.get::<_, i64>(0)?, match r.get_ref(1)? { ValueRef::Blob(b) | ValueRef::Text(b) => b.to_vec(), _ => Vec::new() })),
        |(idx, data)| {
            let parsed = parse_generation_blob(&data);
            if let Some(model) = parsed.model {
                *counts.entry(model.clone()).or_default() += 1;
                if let Ok(u) = u64::try_from(idx) { gen_models.insert(u, model.clone()); }
                if let Some(ls) = parsed.last_step { range_by_step.insert(ls, model); }
            }
            if let (Ok(u), Some(latency_ms)) = (u64::try_from(idx), parsed.latency_ms) {
                gen_timings.insert(u, latency_ms);
            }
        },
    )?;
    let (mut exact_by_step, mut timing_by_step) = (HashMap::new(), HashMap::new());
    if sqlite_table_exists(conn, "steps") {
        let _ = for_each_sqlite_row(
            conn, "SELECT idx, metadata FROM steps WHERE step_type = 15 AND metadata IS NOT NULL",
            |r| Ok((r.get::<_, i64>(0)?, match r.get_ref(1)? { ValueRef::Blob(b) => b.to_vec(), _ => Vec::new() })),
            |(step_idx, bytes)| {
                if let (Ok(step), Some(gen_idx)) = (u64::try_from(step_idx), decode_step_generation_index(&bytes)) {
                    if let Some(model) = gen_models.get(&gen_idx) { exact_by_step.insert(step, model.clone()); }
                    if let Some(&latency_ms) = gen_timings.get(&gen_idx) { timing_by_step.insert(step, latency_ms); }
                }
            },
        );
    }
    let default = counts.into_iter().max_by(|l, r| l.1.cmp(&r.1).then_with(|| r.0.cmp(&l.0))).map(|(m, _)| m);
    let has_any = !exact_by_step.is_empty() || !range_by_step.is_empty() || default.is_some() || !timing_by_step.is_empty();
    Ok(has_any.then_some(NativeModelIndex { exact_by_step, range_by_step, default, timing_by_step }))
}

fn decode_step_generation_index(data: &[u8]) -> Option<u64> {
    let mut cursor = 0;
    while cursor < data.len() {
        let (field, wire, payload, _) = read_pb_field(data, &mut cursor)?;
        if field == 20 && wire == 2 {
            let (mut inner, mut gen_index) = (0, 0u64);
            while inner < payload.len() {
                let (f, w, _, varint) = read_pb_field(payload, &mut inner)?;
                if f == 3 && w == 0 { gen_index = varint.unwrap_or(0); }
            }
            return Some(gen_index);
        }
    }
    None
}

#[derive(Default)]
struct ParsedGeneration {
    model: Option<String>,
    last_step: Option<u64>,
    latency_ms: Option<u64>,
}

fn parse_generation_blob(data: &[u8]) -> ParsedGeneration {
    let (mut base, mut tiered, mut last_step, mut first_token_ms, mut streaming_ms) = (None, None, None, None, None);
    scan_gen_response(data, 0, &mut base, &mut tiered, &mut last_step, &mut first_token_ms, &mut streaming_ms);
    let orch_mapped = match base.as_deref() {
        Some("gemini-flash-worker-agy") => Some("gemini-4-hydrogen"),
        Some(b) if b.starts_with("gemini-pro-orchestrator") => orchestrator_base_model(b),
        _ => None,
    };
    let tiered = tiered.filter(|m| {
        let id = model_id_of(m);
        !(orch_mapped.is_some() && (orchestrator_base_model(&id).is_some() || matches!(id.as_str(), "gemini-flash" | "gemini-flash-worker-agy")))
    });
    let model = [tiered.map(|m| model_id_of(&m)), orch_mapped.map(str::to_string), base.map(|m| model_id_of(&m))]
        .into_iter().flatten().find(|m| is_valid_model_id(m));
    let latency_ms = first_token_ms
        .zip(streaming_ms)
        .and_then(|(first, stream)| first.checked_add(stream))
        .and_then(|total| estimated_latency_ms(0, total));
    ParsedGeneration { model, last_step, latency_ms }
}

fn scan_gen_response(
    data: &[u8], depth: usize, base: &mut Option<String>, tiered: &mut Option<String>,
    last_step: &mut Option<u64>, first_token_ms: &mut Option<i64>, streaming_ms: &mut Option<i64>,
) {
    if depth > 1 { return; }
    let mut cursor = 0;
    let non_placeholder = |p: &[u8]| std::str::from_utf8(p).ok().map(str::trim).filter(|s| !s.is_empty() && !is_internal_model_enum(s)).map(str::to_string);
    while cursor < data.len() {
        let Some((field, wire, payload, _)) = read_pb_field(data, &mut cursor) else { break };
        if wire != 2 { continue; }
        match field {
            11 if first_token_ms.is_none() => *first_token_ms = decode_pb_duration_ms(payload),
            12 if streaming_ms.is_none() => *streaming_ms = decode_pb_duration_ms(payload),
            19 if base.is_none() => *base = non_placeholder(payload),
            21 if tiered.is_none() => *tiered = non_placeholder(payload),
            20 => if let Some((k, v)) = parse_pb_map_entry(payload) { if k == "last_step_index" { *last_step = v.parse().ok(); } }
            1 if depth == 0 => scan_gen_response(payload, depth + 1, base, tiered, last_step, first_token_ms, streaming_ms),
            _ => {}
        }
    }
}

/// Decodes `google.protobuf.Duration` (field 1: int64 seconds, field 2: int32 nanos) into milliseconds.
fn decode_pb_duration_ms(data: &[u8]) -> Option<i64> {
    let (mut seconds, mut nanos, mut cursor) = (0i64, 0i32, 0);
    while cursor < data.len() {
        let (field, wire, _, varint) = read_pb_field(data, &mut cursor)?;
        if wire == 0 {
            if field == 1 { seconds = varint? as i64; }
            else if field == 2 { nanos = (varint? as u32) as i32; }
        }
    }
    let ms = seconds.checked_mul(1000)?.checked_add(i64::from(nanos) / 1_000_000)?;
    (ms >= 0).then_some(ms)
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
        1 | 5 => { *cursor = (*cursor).checked_add(if wire == 1 { 8 } else { 4 })?; (*cursor <= data.len()).then_some((field, wire, &[], None)) }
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
        if b & 0x80 == 0 { return Some(val); }
        shift += 7;
    }
    None
}

// ---------------------------------------------------------------------------
// Transcript reader
// ---------------------------------------------------------------------------

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let (mut selection_events, mut latest_by_step, mut stepless) = (Vec::new(), BTreeMap::new(), Vec::new());
    for_each_jsonl_bytes(path, &[b"PLANNER_RESPONSE", b"Model Selection", b"input_tokens", b"inputTokens"], |idx, bytes| {
        let Ok(row) = serde_json::from_slice::<AgyRow>(bytes) else { return };
        if let Some(model) = row.extract_settings_model_event() { selection_events.push((row.step_index.unwrap_or(0), idx, model)); }
        if let Some(step) = row.step_index {
            if row.kind.as_deref().is_none_or(|t| t == "PLANNER_RESPONSE") { latest_by_step.insert(step, row); }
        } else if row.is_countable() {
            stepless.push(row);
        }
    })?;

    selection_events.sort_by_key(|(step, idx, _)| (*step, *idx));
    let selection_by_step: BTreeMap<u64, Option<String>> = selection_events.into_iter().map(|(s, _, m)| (s, m)).collect();
    let fallback_selection = selection_by_step.is_empty().then(|| sibling_settings_model(path)).flatten();
    let (native_index, mtime) = (load_native_model_index(path), file_mtime(path));

    let ordered = latest_by_step.into_iter().map(|(s, r)| (Some(s), r)).chain(stepless.into_iter().map(|r| (None, r)));
    for (step, row) in ordered {
        if !row.is_countable() { continue; }
        let Some(counter) = row.extract_tokens() else { continue };
        let latency_ms = native_index.as_ref().and_then(|idx| idx.timing_for_step(step));
        let counter = counter.with_estimated_latency_ms(latency_ms);
        let Some(time) = first_timestamp(&[&row.timestamp, &row.time, &row.created_at, &row.created_at_camel, &row.date], mtime) else { continue };
        let raw_model = row.model.as_deref().map(str::trim);
        let is_internal_enum = raw_model.is_some_and(is_internal_model_enum);
        let explicit = raw_model.and_then(parse_model_label);
        let selected = step
            .and_then(|s| selection_by_step.range(..=s).next_back().map(|(_, m)| m.clone()))
            .unwrap_or_else(|| fallback_selection.clone());
        let native = native_index.as_ref().and_then(|idx| idx.model_for_step(step)).map(str::to_string);
        let candidate = if is_internal_enum { native.clone().or(selected) } else { explicit.or(selected) };
        let resolved = match candidate {
            Some(ref m) if orchestrator_base_model(m).is_some() => native.or_else(|| orchestrator_base_model(m).map(str::to_string)),
            Some(ref m) if is_orchestrator_worker(m) => native.filter(|nm| !is_unresolved_worker_target(nm)).or_else(|| Some("gemini-4-hydrogen".to_string())),
            Some(m) => Some(m),
            None => native,
        };
        record_sample(delta, time, resolved, counter);
    }
    Ok(())
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    fn pb_varint(mut v: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 { b |= 0x80; }
            out.push(b);
            if v == 0 { return out; }
        }
    }
    fn pb_len(f: u64, p: &[u8]) -> Vec<u8> { [pb_varint((f << 3) | 2), pb_varint(p.len() as u64), p.to_vec()].concat() }
    fn pb_u64(f: u64, v: u64) -> Vec<u8> { [pb_varint(f << 3), pb_varint(v)].concat() }
    fn pb_duration(seconds: u64, nanos: u64) -> Vec<u8> {
        let mut buf = Vec::new();
        if seconds > 0 { buf.extend(pb_u64(1, seconds)); }
        if nanos > 0 { buf.extend(pb_u64(2, nanos)); }
        buf
    }

    #[test]
    fn extracts_protobuf_first_token_and_streaming_latency_per_step() {
        let dir = std::env::temp_dir().join(format!("ecpa-agy-speed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let logs = dir.join("brain/sess-speed/.system_generated/logs");
        let convs = dir.join("conversations");
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir_all(&convs).unwrap();

        let ts = chrono::Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap().to_rfc3339();
        let transcript = logs.join("transcript.jsonl");
        let lines = [
            json!({"type": "PLANNER_RESPONSE", "status": "DONE", "step_index": 1, "model": "gemini-3.1-pro-preview", "timestamp": ts, "input_tokens": 800, "output_tokens": 400}),
            json!({"type": "PLANNER_RESPONSE", "status": "DONE", "step_index": 2, "model": "gemini-3.1-pro-preview", "timestamp": ts, "input_tokens": 500, "output_tokens": 150}),
            json!({"type": "PLANNER_RESPONSE", "status": "DONE", "step_index": 3, "model": "gemini-3.1-pro-preview", "timestamp": ts, "input_tokens": 500, "output_tokens": 300}),
        ];
        fs::write(&transcript, lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();

        let conn = Connection::open(convs.join("sess-speed.db")).unwrap();
        conn.execute_batch("CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB); CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, metadata BLOB);").unwrap();
        // gen 0: first_token = 5.220s, streaming = 0.435s => 5655ms
        let mut inner0 = pb_len(19, b"gemini-3.1-pro-preview");
        inner0.extend(pb_len(11, &pb_duration(5, 220_000_000)));
        inner0.extend(pb_len(12, &pb_duration(0, 435_000_000)));
        let gen0 = pb_len(1, &inner0);
        // gen 1: first_token = 1s, streaming = 1s => 2000ms (step 2 has only 150 output tokens -> filtered by 200-token guard)
        let mut inner1 = pb_len(19, b"gemini-3.1-pro-preview");
        inner1.extend(pb_len(11, &pb_duration(1, 0)));
        inner1.extend(pb_len(12, &pb_duration(1, 0)));
        let gen1 = pb_len(1, &inner1);
        conn.execute("INSERT INTO gen_metadata (idx, data) VALUES (0, ?1), (1, ?2)", (&gen0, &gen1)).unwrap();
        // step 1 -> gen 0 (omitted varint = 0), step 2 -> gen 1, step 3 has no native step row (no timing)
        let step1_meta = pb_len(20, &[]);
        let step2_meta = pb_len(20, &pb_u64(3, 1));
        conn.execute("INSERT INTO steps (idx, step_type, metadata) VALUES (1, 15, ?1), (2, 15, ?2)", (&step1_meta, &step2_meta)).unwrap();
        drop(conn);

        let mut delta = FileDelta::default();
        read_file(&transcript, &mut delta).unwrap();
        let c = delta.daily.get(&("2026-10-29".into(), "gemini-3.1-pro-preview".into())).unwrap();
        assert_eq!(c.output_tokens, 850);
        assert_eq!(c.est_speed_output_tokens, 400);
        assert_eq!(c.est_speed_duration_ms, 5655);
        assert_eq!((c.speed_output_tokens, c.speed_generation_ms), (0, 0));
        let _ = fs::remove_dir_all(&dir);
    }
}
