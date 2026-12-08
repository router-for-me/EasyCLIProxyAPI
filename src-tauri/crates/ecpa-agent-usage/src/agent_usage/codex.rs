use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::BufRead;
use std::path::{Path, PathBuf};

use super::zstd_frames::{is_zstd_path, open_jsonl_reader};
use super::{
    bytes_contains, collect_files_under, env_path, estimated_latency_ms, file_name_str,
    first_counter, for_each_jsonl_bytes, parse_timestamp_value, record_sample, sample_time,
    sanitize_model_name, sanitize_opt, string_field, FileDelta, SourceSyncContext, UsageCounter,
    MAX_JSON_LINE_BYTES,
};

const LINE_HEAD_BYTES: usize = 512;
const SAME_FLUSH_SLACK_MS: i64 = 100;

enum TimingLine {
    Boundary,
    ToolOutput,
    ModelOutput,
    UsageRecord(RawUsage),
    TurnReset,
}

#[derive(Deserialize)]
struct CodexTimingLine {
    #[serde(default)]
    timestamp: Option<Value>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    payload: Option<CodexTimingPayload>,
}

#[derive(Deserialize)]
struct CodexTimingPayload {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    role: Option<String>,
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn head_str<'a>(head: &'a [u8], needle: &[u8]) -> Option<&'a str> {
    let start = find_bytes(head, needle)? + needle.len();
    let len = head[start..].iter().position(|b| *b == b'"')?;
    std::str::from_utf8(&head[start..start + len]).ok()
}

fn classify_response_payload(kind: &str, role: Option<&str>) -> Option<TimingLine> {
    match kind {
        "message" => match role? {
            "assistant" => Some(TimingLine::ModelOutput),
            _ => Some(TimingLine::Boundary),
        },
        "reasoning" => Some(TimingLine::ModelOutput),
        item if item.ends_with("_output") => Some(TimingLine::ToolOutput),
        item if item.ends_with("_call") => Some(TimingLine::ModelOutput),
        _ => None,
    }
}

fn classify_non_usage_bytes(bytes: &[u8]) -> Option<(i64, TimingLine)> {
    let head = &bytes[..bytes.len().min(LINE_HEAD_BYTES)];
    if let Some(at) = find_bytes(head, b"\"payload\":{") {
        let (env, pay) = head.split_at(at);
        if let (Some(top), Some(ts_str)) = (head_str(env, b"\"type\":\""), head_str(env, b"\"timestamp\":\"")) {
            let fast_kind = match top {
                "response_item" => head_str(pay, b"\"type\":\"")
                    .and_then(|pt| classify_response_payload(pt, head_str(pay, b"\"role\":\""))),
                "event_msg" => match head_str(pay, b"\"type\":\"") {
                    Some("task_started" | "turn_aborted") => Some(TimingLine::TurnReset),
                    _ => None,
                },
                _ => return None,
            };
            if let (Some(kind), Ok(dt)) = (fast_kind, DateTime::parse_from_rfc3339(ts_str)) {
                return Some((dt.timestamp_millis(), kind));
            }
        }
    }
    let meta = serde_json::from_slice::<CodexTimingLine>(bytes).ok()?;
    let payload = meta.payload.as_ref()?;
    let kind = match meta.kind.as_deref()? {
        "response_item" => classify_response_payload(payload.kind.as_deref()?, payload.role.as_deref()),
        "event_msg" => match payload.kind.as_deref()? {
            "task_started" | "turn_aborted" => Some(TimingLine::TurnReset),
            _ => None,
        },
        _ => None,
    }?;
    let ts_ms = meta.timestamp.as_ref().and_then(parse_timestamp_value)?.timestamp_millis();
    Some((ts_ms, kind))
}

#[derive(Debug, Default)]
struct RequestTimer {
    last_boundary_ms: Option<i64>,
    last_token_count_ms: Option<i64>,
    request_start_ms: Option<i64>,
    last_model_output_ms: Option<i64>,
    tool_output_after_model_output_ms: Option<i64>,
    usage_record: Option<(i64, RawUsage)>,
}

impl RequestTimer {
    fn observe(&mut self, ts_ms: i64, kind: TimingLine) {
        match kind {
            TimingLine::Boundary => {
                self.last_boundary_ms = self.last_boundary_ms.max(Some(ts_ms));
                self.request_start_ms = None;
                self.last_model_output_ms = None;
                self.tool_output_after_model_output_ms = None;
                self.usage_record = None;
            }
            TimingLine::ToolOutput => {
                self.last_boundary_ms = self.last_boundary_ms.max(Some(ts_ms));
                if self.last_model_output_ms.is_some() {
                    self.tool_output_after_model_output_ms = Some(ts_ms);
                }
            }
            TimingLine::ModelOutput => {
                let trails_token_count = self.request_start_ms.is_none()
                    && self.last_token_count_ms.is_some_and(|at| ts_ms.saturating_sub(at) <= SAME_FLUSH_SLACK_MS);
                if trails_token_count { return; }
                if self.request_start_ms.is_none() { self.request_start_ms = self.last_boundary_ms; }
                self.last_model_output_ms = Some(ts_ms);
                self.tool_output_after_model_output_ms = None;
            }
            TimingLine::UsageRecord(usage) => {
                self.usage_record = Some((ts_ms, usage));
            }
            TimingLine::TurnReset => {
                *self = RequestTimer {
                    last_boundary_ms: self.last_boundary_ms.max(Some(ts_ms)),
                    last_token_count_ms: self.last_token_count_ms,
                    ..RequestTimer::default()
                };
            }
        }
    }

    fn observe_non_usage_bytes(&mut self, bytes: &[u8]) {
        if !bytes_contains(bytes, b"response_item")
            && !bytes_contains(bytes, b"task_started")
            && !bytes_contains(bytes, b"turn_aborted")
        {
            return;
        }
        if let Some((ts_ms, kind)) = classify_non_usage_bytes(bytes) {
            self.observe(ts_ms, kind);
        }
    }

    fn observe_value(&mut self, value: &Value) {
        let Some(ts_ms) = value.get("timestamp").and_then(parse_timestamp_value).map(|dt| dt.timestamp_millis()) else {
            return;
        };
        let top = value.get("type").and_then(Value::as_str);
        let payload = value.get("payload").and_then(Value::as_object);
        let pay_type = payload.and_then(|p| p.get("type")).and_then(Value::as_str);
        if top == Some("turn_context") {
            self.observe(ts_ms, TimingLine::Boundary);
        } else if top == Some("token_usage_record") || pay_type == Some("token_usage_record") {
            let raw = payload.and_then(|p| {
                p.get("token_usage").or_else(|| p.get("usage"))
                    .and_then(Value::as_object).and_then(parse_raw_usage)
                    .or_else(|| parse_raw_usage(p))
            });
            if let Some(usage) = raw { self.observe(ts_ms, TimingLine::UsageRecord(usage)); }
        } else if top == Some("response_item") {
            if let Some(kind) = payload.and_then(|p| classify_response_payload(
                p.get("type")?.as_str()?,
                p.get("role").and_then(Value::as_str),
            )) {
                self.observe(ts_ms, kind);
            }
        } else if top == Some("event_msg") && matches!(pay_type, Some("task_started" | "turn_aborted")) {
            self.observe(ts_ms, TimingLine::TurnReset);
        }
    }

    fn finish_request(&mut self, token_count_ms: Option<i64>, last: Option<&RawUsage>) -> Option<u64> {
        let start_ms = self.request_start_ms.or(self.last_boundary_ms);
        let record_end_ms = self.usage_record.take()
            .filter(|(_, u)| last.is_none_or(|l| u.input == l.input && u.cached == l.cached && u.output == l.output))
            .map(|(ts, _)| ts);
        let token_count_waited_for_tools = match (self.tool_output_after_model_output_ms, token_count_ms) {
            (Some(tool_ms), Some(tc_ms)) => tc_ms.saturating_sub(tool_ms) <= SAME_FLUSH_SLACK_MS,
            (Some(_), None) => true,
            (None, _) => false,
        };
        let end_ms = record_end_ms.or(if token_count_waited_for_tools {
            self.last_model_output_ms
        } else {
            token_count_ms
        });
        *self = RequestTimer {
            last_boundary_ms: self.last_boundary_ms.max(token_count_ms),
            last_token_count_ms: token_count_ms,
            ..RequestTimer::default()
        };
        estimated_latency_ms(start_ms?, end_ms?)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct RawUsage {
    pub input: u64,
    pub cached: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl RawUsage {
    fn is_zero(self) -> bool { (self.input | self.cached | self.cache_write | self.output | self.reasoning) == 0 }
    fn monotonic_ge(self, p: Self) -> bool {
        self.input >= p.input && self.cached >= p.cached && self.cache_write >= p.cache_write && self.output >= p.output && self.reasoning >= p.reasoning
    }
    fn saturating_sub(self, p: Self) -> Self {
        Self {
            input: self.input.saturating_sub(p.input), cached: self.cached.saturating_sub(p.cached),
            cache_write: self.cache_write.saturating_sub(p.cache_write), output: self.output.saturating_sub(p.output),
            reasoning: self.reasoning.saturating_sub(p.reasoning),
        }
    }
    fn to_counter(self) -> Option<UsageCounter> {
        let cached = self.cached.min(self.input);
        let cw = self.cache_write.min(self.input.saturating_sub(cached));
        UsageCounter::new(self.input.saturating_sub(cached).saturating_sub(cw), self.output, cached, cw, self.reasoning)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SnapshotSignature { total: Option<RawUsage>, last: Option<RawUsage> }

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ParentUsageEvent { pub total_sig: Option<RawUsage>, pub delta_sig: RawUsage }

#[derive(Debug, Clone, Default)]
struct RolloutMeta { thread_id: Option<String>, parent_id: Option<String>, ordinal: Option<u64> }

#[derive(Debug, Default)]
pub(super) struct CodexSourceIndex {
    /// Pre-indexed embedded filename UUID -> matching rollout paths (O(1) lookup).
    by_filename_uuid: HashMap<String, Vec<PathBuf>>,
    non_uuid_files: Vec<PathBuf>,
    full_header_scan_done: bool,
    by_thread: HashMap<String, Vec<PathBuf>>,
    meta_by_path: HashMap<PathBuf, RolloutMeta>,
    timeline_cache: HashMap<PathBuf, Vec<ParentUsageEvent>>,
}

impl CodexSourceIndex {
    pub(super) fn build(files: &[PathBuf]) -> Self {
        let (mut by_filename_uuid, mut non_uuid_files): (HashMap<String, Vec<PathBuf>>, Vec<PathBuf>) =
            (HashMap::with_capacity(files.len()), Vec::new());
        for path in files {
            if let Some(uuid) = extract_filename_uuid(path) { by_filename_uuid.entry(uuid).or_default().push(path.clone()); }
            else { non_uuid_files.push(path.clone()); }
        }
        Self { by_filename_uuid, non_uuid_files, ..Self::default() }
    }

    fn meta_for(&mut self, path: &Path) -> RolloutMeta {
        self.meta_by_path.entry(path.to_path_buf()).or_insert_with(|| read_rollout_meta(path)).clone()
    }

    fn ensure_full_header_scan(&mut self) {
        if self.full_header_scan_done { return; }
        self.full_header_scan_done = true;
        for path in self.non_uuid_files.clone() {
            if let Some(tid) = self.meta_for(&path).thread_id {
                let entry = self.by_thread.entry(tid).or_default();
                if !entry.contains(&path) { entry.push(path); }
            }
        }
        for paths in self.by_thread.values_mut() {
            paths.sort_by(|l, r| self.meta_by_path.get(l).and_then(|m| m.ordinal).cmp(&self.meta_by_path.get(r).and_then(|m| m.ordinal)).then_with(|| l.cmp(r)));
        }
    }

    fn filename_matches_count(&self, thread_id: &str) -> usize {
        self.by_filename_uuid.get(thread_id).map_or_else(
            || self.non_uuid_files.iter().filter(|p| file_name_str(p).is_some_and(|n| n.contains(thread_id))).count(),
            Vec::len,
        )
    }

    fn find_paths_for_thread(&mut self, thread_id: &str) -> Vec<PathBuf> {
        if let Some(cached) = self.by_thread.get(thread_id) { return cached.clone(); }
        let mut matches = self.by_filename_uuid.get(thread_id).cloned().unwrap_or_else(|| {
            self.non_uuid_files.iter().filter(|p| file_name_str(p).is_some_and(|n| n.contains(thread_id))).cloned().collect()
        });
        if !matches.is_empty() {
            matches.sort_by(|l, r| self.meta_for(l).ordinal.cmp(&self.meta_for(r).ordinal).then_with(|| l.cmp(r)));
            self.by_thread.insert(thread_id.to_string(), matches.clone());
            return matches;
        }
        self.ensure_full_header_scan();
        self.by_thread.get(thread_id).cloned().unwrap_or_default()
    }

    fn ancestor_paths(&mut self, path: &Path) -> Vec<PathBuf> {
        let meta = self.meta_for(path);
        let mut ancestors: Vec<PathBuf> = meta.parent_id.as_deref()
            .map(|pid| self.find_paths_for_thread(pid).into_iter().filter(|p| p != path).collect())
            .unwrap_or_default();
        if let Some(tid) = &meta.thread_id {
            if self.filename_matches_count(tid) > 1 || self.full_header_scan_done {
                for sibling in self.find_paths_for_thread(tid) {
                    if sibling == path { break; }
                    if !ancestors.contains(&sibling) { ancestors.push(sibling); }
                }
            }
        }
        ancestors
    }

    fn events_for_path(&mut self, path: &Path) -> &[ParentUsageEvent] {
        self.timeline_cache.entry(path.to_path_buf()).or_insert_with(|| {
            parse_rollout_events(path).unwrap_or_default().into_iter()
                .map(|e| ParentUsageEvent { total_sig: e.total_sig, delta_sig: e.raw_delta }).collect()
        })
    }
}

fn extract_filename_uuid(path: &Path) -> Option<String> {
    let name = file_name_str(path)?;
    let b = name.as_bytes();
    (0..=b.len().checked_sub(36)?).rev().find_map(|i| {
        b[i..i + 36].iter().enumerate()
            .all(|(k, &c)| match k { 8 | 13 | 18 | 23 => c == b'-', _ => c.is_ascii_hexdigit() })
            .then(|| name[i..i + 36].to_string())
    })
}

pub(super) fn logical_filename(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    name.strip_suffix(".zst").or_else(|| name.strip_suffix(".zstd")).map_or(name.clone(), str::to_string)
}

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let base = env_path("CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
    let mut best: BTreeMap<String, (bool, bool, PathBuf)> = BTreeMap::new();
    for (is_active, sub) in [(true, "sessions"), (false, "archived_sessions")] {
        let mut found = Vec::new();
        collect_files_under(&base.join(sub), &mut found, &|p| {
            file_name_str(p).is_some_and(|n| n.ends_with(".jsonl") || n.ends_with(".jsonl.zst"))
        });
        for path in found {
            let (logical, uncompressed) = (logical_filename(&path), !is_zstd_path(&path));
            if !best.get(&logical).is_some_and(|(pa, pu, _)| (*pa, *pu) >= (is_active, uncompressed)) {
                best.insert(logical, (is_active, uncompressed, path));
            }
        }
    }
    best.into_values().map(|(_, _, p)| p).collect()
}

pub(super) fn normalize_codex_model(raw: &str) -> String {
    let tail = raw.trim().rsplit_once('/').map_or(raw.trim(), |(_, r)| r).to_ascii_lowercase();
    let b = tail.as_bytes();
    let stripped = if b.len() > 11 && b[b.len() - 11..].iter().enumerate().all(|(i, &c)| match i { 0 | 5 | 8 => c == b'-', _ => c.is_ascii_digit() }) {
        &tail[..b.len() - 11]
    } else if let Some((head, suf)) = tail.rsplit_once('-') {
        if !head.is_empty() && suf.len() == 8 && suf.bytes().all(|c| c.is_ascii_digit()) { head } else { &tail }
    } else { &tail };
    sanitize_model_name(stripped)
}

fn read_rollout_meta(path: &Path) -> RolloutMeta {
    let Ok(mut reader) = open_jsonl_reader(path) else { return RolloutMeta::default() };
    let mut buf = Vec::with_capacity(1024);
    for _ in 0..32 {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 { break; }
        if buf.len() > MAX_JSON_LINE_BYTES || !bytes_contains(&buf, b"session_meta") { continue; }
        let Ok(value) = serde_json::from_slice::<Value>(&buf) else { continue };
        if value.get("type").and_then(Value::as_str) != Some("session_meta") { continue; }
        let Some(payload) = value.get("payload").and_then(Value::as_object) else { continue };
        let parent_id = string_field(payload, &["forked_from_id"]).or_else(|| {
            payload.get("source").and_then(|s| s.pointer("/subagent/thread_spawn/parent_thread_id"))
                .and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
        });
        return RolloutMeta { thread_id: string_field(payload, &["id", "thread_id"]), parent_id, ordinal: payload.get("ordinal").and_then(Value::as_u64) };
    }
    RolloutMeta::default()
}

fn parse_raw_usage(map: &Map<String, Value>) -> Option<RawUsage> {
    let (input, output, cached, cache_write, reasoning) = (
        first_counter(map, &["input_tokens", "inputTokens", "prompt_tokens"]),
        first_counter(map, &["output_tokens", "outputTokens", "completion_tokens"]),
        first_counter(map, &["cached_input_tokens", "cache_read_input_tokens", "cachedInputTokens", "cacheReadTokens"]),
        first_counter(map, &["cache_write_input_tokens", "cache_creation_input_tokens", "cacheWriteInputTokens", "cacheCreationTokens"]),
        first_counter(map, &["reasoning_output_tokens", "reasoningOutputTokens", "reasoning_tokens"]),
    );
    (input.is_some() || output.is_some() || cached.is_some() || cache_write.is_some() || reasoning.is_some()).then_some(RawUsage {
        input: input.unwrap_or(0), cached: cached.unwrap_or(0), cache_write: cache_write.unwrap_or(0),
        output: output.unwrap_or(0), reasoning: reasoning.unwrap_or(0),
    })
}

fn model_from_record(value: &Value) -> Option<String> {
    let keys = ["model", "model_name", "modelName"];
    let payload = value.get("payload")?.as_object()?;
    let raw = match value.get("type").and_then(Value::as_str)? {
        "turn_context" => string_field(payload, &keys)
            .or_else(|| payload.get("info").and_then(Value::as_object).and_then(|i| string_field(i, &keys))),
        "event_msg" => match payload.get("type").and_then(Value::as_str) {
            Some("thread_settings_applied") => payload.get("thread_settings").and_then(Value::as_object).and_then(|s| string_field(s, &keys)),
            Some("token_count") => payload.get("info").and_then(Value::as_object).and_then(|i| string_field(i, &keys))
                .or_else(|| string_field(payload, &keys)),
            _ => None,
        },
        _ => None,
    }?;
    sanitize_opt(&normalize_codex_model(&raw))
}

pub(super) struct ParsedCodexEvent {
    pub time: DateTime<Local>,
    pub model: Option<String>,
    pub total_sig: Option<RawUsage>,
    pub raw_delta: RawUsage,
    pub counter: UsageCounter,
}

fn diff_totals(total: RawUsage, previous: Option<RawUsage>) -> Option<RawUsage> {
    match previous {
        Some(prev) if total.monotonic_ge(prev) => { let d = total.saturating_sub(prev); (!d.is_zero()).then_some(d) }
        None if !total.is_zero() => Some(total),
        _ => None,
    }
}

pub(super) fn parse_rollout_events(path: &Path) -> Result<Vec<ParsedCodexEvent>, ()> {
    let (mut events, mut current_model, mut pending_rec) = (Vec::new(), None, None);
    let (mut last_by_lane, mut prev_sig, mut prev_totals) = (HashMap::<String, SnapshotSignature>::new(), None, None);
    let mut timer = RequestTimer::default();

    for_each_jsonl_bytes(path, &[], |_, bytes| {
        let is_usage_or_ctx = bytes_contains(bytes, b"token_count")
            || bytes_contains(bytes, b"turn_context")
            || bytes_contains(bytes, b"thread_settings_applied")
            || bytes_contains(bytes, b"token_usage_record");
        if !is_usage_or_ctx {
            timer.observe_non_usage_bytes(bytes);
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else { return };
        timer.observe_value(&value);
        if let Some(m) = model_from_record(&value) { current_model = Some(m); }
        let Some(payload) = value.get("payload").and_then(Value::as_object) else { return };
        let is_usage_record = value.get("type").and_then(Value::as_str) == Some("token_usage_record")
            || payload.get("type").and_then(Value::as_str) == Some("token_usage_record");
        if is_usage_record {
            let raw = payload.get("token_usage").or_else(|| payload.get("usage"))
                .and_then(Value::as_object).and_then(parse_raw_usage).or_else(|| parse_raw_usage(payload));
            if let Some(rec) = raw.filter(|r| !r.is_zero()) { pending_rec = Some(rec); }
            return;
        }
        if payload.get("type").and_then(Value::as_str) != Some("token_count") { return; }

        let info = payload.get("info").and_then(Value::as_object);
        let total_u = info.and_then(|i| i.get("total_token_usage")).and_then(Value::as_object).and_then(parse_raw_usage);
        let last_u = info.and_then(|i| i.get("last_token_usage")).and_then(Value::as_object).and_then(parse_raw_usage);
        let fallback_u = payload.get("usage").and_then(Value::as_object).and_then(parse_raw_usage);
        if total_u.is_none() && last_u.is_none() && fallback_u.is_none() { return; }
        let lane = payload.get("rate_limits").and_then(|r| r.get("limit_id")).and_then(Value::as_str).unwrap_or("").to_string();
        let sig = SnapshotSignature { total: total_u, last: last_u.or(fallback_u) };
        if last_by_lane.get(&lane) == Some(&sig) || prev_sig == Some(sig) { return; }
        last_by_lane.insert(lane, sig);
        prev_sig = Some(sig);

        let delta = if let Some(last) = last_u.filter(|u| !u.is_zero()) {
            pending_rec = None; Some(last)
        } else if last_u.is_some_and(RawUsage::is_zero) {
            pending_rec.take().or_else(|| total_u.and_then(|t| diff_totals(t, prev_totals)))
        } else if let Some(total) = total_u {
            pending_rec = None; diff_totals(total, prev_totals)
        } else {
            pending_rec = None; fallback_u.filter(|u| !u.is_zero())
        };
        if let Some(total) = total_u { prev_totals = Some(total); }
        let (Some(raw_delta), Some(time)) = (delta.filter(|u| !u.is_zero()), sample_time(&value, path)) else { return };
        let token_count_ms = value.get("timestamp").and_then(parse_timestamp_value).map(|dt| dt.timestamp_millis());
        let latency_ms = timer.finish_request(token_count_ms, last_u.filter(|u| !u.is_zero()).as_ref());
        let Some(counter) = raw_delta.to_counter().map(|c| c.with_estimated_latency_ms(latency_ms)) else { return };
        let model = model_from_record(&value)
            .or_else(|| info.and_then(|i| i.get("last_token_usage")).and_then(Value::as_object).and_then(|u| string_field(u, &["model", "modelName"])).and_then(|m| sanitize_opt(&normalize_codex_model(&m))))
            .or_else(|| current_model.clone());
        events.push(ParsedCodexEvent { time, model, total_sig: total_u, raw_delta, counter });
    })?;
    Ok(events)
}

fn strip_replayed_prefix(child: Vec<ParsedCodexEvent>, ancestors: &[&[ParentUsageEvent]]) -> Vec<ParsedCodexEvent> {
    if child.is_empty() || ancestors.is_empty() { return child; }
    let matches = |p: &ParentUsageEvent, c: &ParsedCodexEvent| {
        p.delta_sig == c.raw_delta && match (p.total_sig, c.total_sig) { (Some(a), Some(b)) => a == b, _ => true }
    };
    let mut max_prefix = 0usize;
    for parent in ancestors {
        for start in 0..parent.len() {
            if !matches(&parent[start], &child[0]) { continue; }
            let mut m = 1usize;
            while m < child.len() && start + m < parent.len() && matches(&parent[start + m], &child[m]) { m += 1; }
            max_prefix = max_prefix.max(m);
        }
    }
    child.into_iter().skip(max_prefix).collect()
}

pub(super) fn apply_parsed_events(path: &Path, events: Vec<ParsedCodexEvent>, ctx: &mut SourceSyncContext, delta: &mut FileDelta) {
    let events = if let Some(index) = ctx.codex_index.as_mut() {
        index.timeline_cache.entry(path.to_path_buf()).or_insert_with(|| {
            events.iter().map(|e| ParentUsageEvent { total_sig: e.total_sig, delta_sig: e.raw_delta }).collect()
        });
        let ancestors = index.ancestor_paths(path);
        if ancestors.is_empty() {
            events
        } else {
            let timelines: Vec<Vec<ParentUsageEvent>> = ancestors.iter().map(|a| index.events_for_path(a).to_vec()).collect();
            let refs: Vec<&[ParentUsageEvent]> = timelines.iter().map(Vec::as_slice).collect();
            strip_replayed_prefix(events, &refs)
        }
    } else { events };
    for event in events { record_sample(delta, event.time, event.model, event.counter); }
}

pub(super) fn read_file(path: &Path, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    let events = parse_rollout_events(path)?;
    apply_parsed_events(path, events, ctx, delta);
    Ok(())
}

#[cfg(test)]
pub(super) fn extract_single_token_count(value: &Value) -> Option<(UsageCounter, Option<String>)> {
    let payload = value.get("payload")?.as_object()?;
    if payload.get("type").and_then(Value::as_str) != Some("token_count") { return None; }
    let usage = payload.get("info").and_then(Value::as_object)
        .and_then(|o| o.get("last_token_usage").or_else(|| o.get("total_token_usage")).and_then(Value::as_object))
        .or_else(|| payload.get("usage").and_then(Value::as_object))?;
    let counter = parse_raw_usage(usage)?.to_counter()?;
    let model = model_from_record(value).or_else(|| string_field(usage, &["model", "modelName"]).and_then(|m| sanitize_opt(&normalize_codex_model(&m))));
    Some((counter, model))
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use serde_json::json;

    #[test]
    fn tracks_request_timer_with_token_usage_record_tool_wait_and_turn_reset() {
        let dir = std::env::temp_dir().join(format!("ecpa-codex-speed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rollout-speed.jsonl");
        let base = Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap();
        let ts = |ms: i64| (base + Duration::milliseconds(ms)).to_rfc3339();

        // Format lines with real Codex field ordering (timestamp, type, payload) as well as Value serialization.
        let lines = vec![
            // Request 1: user boundary (0ms) -> model output (2000ms) -> token_usage_record (2500ms) -> delayed token_count (9000ms)
            // Expects 2500ms from token_usage_record
            format!(r#"{{"timestamp":"{}","type":"turn_context","payload":{{"model":"gpt-5.4"}}}}"#, ts(0)),
            format!(r#"{{"timestamp":"{}","type":"response_item","payload":{{"type":"reasoning","summary":[]}}}}"#, ts(2_000)),
            format!(r#"{{"timestamp":"{}","type":"token_usage_record","payload":{{"usage":{{"input_tokens":500,"cached_input_tokens":100,"output_tokens":250}}}}}}"#, ts(2_500)),
            format!(r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":500,"cached_input_tokens":100,"output_tokens":250}},"last_token_usage":{{"input_tokens":500,"cached_input_tokens":100,"output_tokens":250}}}}}}}}"#, ts(9_000)),
            // Request 2 (legacy tool wait): tool output boundary (10_000ms) -> model function_call (14_000ms) -> tool_output (25_000ms) -> token_count right after tool_output (25_020ms)
            // token_count waited for tools -> uses last_model_output_ms (14_000) - start (10_000) = 4000ms
            format!(r#"{{"timestamp":"{}","type":"response_item","payload":{{"type":"function_call_output","output":"ok"}}}}"#, ts(10_000)),
            format!(r#"{{"timestamp":"{}","type":"response_item","payload":{{"type":"function_call","name":"shell"}}}}"#, ts(14_000)),
            format!(r#"{{"timestamp":"{}","type":"response_item","payload":{{"type":"function_call_output","output":"done"}}}}"#, ts(25_000)),
            format!(r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":900,"cached_input_tokens":200,"output_tokens":550}},"last_token_usage":{{"input_tokens":400,"cached_input_tokens":100,"output_tokens":300}}}}}}}}"#, ts(25_020)),
            // Aborted attempt followed by turn reset (task_started at 40_000ms), then Request 3 via json! (alphabetical keys)
            format!(r#"{{"timestamp":"{}","type":"response_item","payload":{{"type":"message","role":"assistant","content":[]}}}}"#, ts(26_000)),
            json!({"timestamp": ts(40_000), "type": "event_msg", "payload": {"type": "task_started"}}).to_string(),
            json!({"timestamp": ts(42_000), "type": "response_item", "payload": {"type": "message", "role": "assistant"}}).to_string(),
            json!({"timestamp": ts(43_000), "type": "event_msg", "payload": {"type": "token_count", "info": {
                "total_token_usage": {"input_tokens": 1200, "cached_input_tokens": 200, "output_tokens": 750},
                "last_token_usage": {"input_tokens": 300, "cached_input_tokens": 0, "output_tokens": 200}
            }}}).to_string(),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();

        let (mut ctx, mut delta) = (SourceSyncContext::default(), FileDelta::default());
        read_file(&path, &mut ctx, &mut delta).unwrap();
        let c = delta.daily.get(&("2026-10-29".into(), "gpt-5.4".into())).unwrap();
        assert_eq!(c.output_tokens, 750);
        assert_eq!(c.est_speed_output_tokens, 750);
        // 2500 + 4000 + 3000 = 9500ms
        assert_eq!(c.est_speed_duration_ms, 9_500);
        assert_eq!((c.speed_output_tokens, c.speed_generation_ms), (0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fast_path_falls_through_past_512_bytes_and_extreme_timestamps_do_not_overflow() {
        let base = Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap();
        let ts = base.to_rfc3339();
        let padding = "x".repeat(600);
        // Envelope order has timestamp/type/payload, with nested "type":"output_text" + >512B content before top-level payload.type/role.
        let long_msg = format!(
            r#"{{"timestamp":"{ts}","type":"response_item","payload":{{"content":[{{"type":"output_text","text":"{padding}"}}],"role":"assistant","type":"message"}}}}"#
        );
        let (parsed_ts, kind) = classify_non_usage_bytes(long_msg.as_bytes()).expect("should fall through to CodexTimingLine");
        assert_eq!(parsed_ts, base.timestamp_millis());
        assert!(matches!(kind, TimingLine::ModelOutput));

        // Extreme i64 timestamps must not overflow in saturating_sub checks.
        let mut timer = RequestTimer::default();
        timer.last_token_count_ms = Some(i64::MAX);
        timer.observe(i64::MIN, TimingLine::ModelOutput);
        timer.last_model_output_ms = Some(1_000);
        timer.observe(i64::MIN, TimingLine::ToolOutput);
        assert_eq!(timer.finish_request(Some(i64::MAX), None), None);

        // Boundary (e.g., new user turn without task_started) must clear stale request_start_ms
        let mut turn_timer = RequestTimer::default();
        turn_timer.observe(1_000, TimingLine::Boundary);
        turn_timer.observe(2_000, TimingLine::ModelOutput); // orphaned output without token_count
        turn_timer.observe(600_000, TimingLine::Boundary); // 10 minutes later: new user turn
        turn_timer.observe(602_000, TimingLine::ModelOutput);
        assert_eq!(turn_timer.finish_request(Some(603_500), None), Some(3_500));
    }
}
