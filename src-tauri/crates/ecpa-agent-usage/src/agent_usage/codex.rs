use chrono::{DateTime, Local};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::BufRead;
use std::path::{Path, PathBuf};

use super::zstd_frames::{is_zstd_path, open_jsonl_reader};
use super::{
    bytes_contains, collect_files_under, env_path, first_counter, for_each_jsonl_value,
    record_sample, sample_time, sanitize_model_name, string_field, FileDelta, SourceSyncContext,
    UsageCounter, MAX_JSON_LINE_BYTES,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(super) struct RawUsage {
    pub input: u64,
    pub cached: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl RawUsage {
    fn is_zero(self) -> bool {
        (self.input | self.cached | self.cache_write | self.output | self.reasoning) == 0
    }
    fn monotonic_ge(self, prev: Self) -> bool {
        self.input >= prev.input
            && self.cached >= prev.cached
            && self.cache_write >= prev.cache_write
            && self.output >= prev.output
            && self.reasoning >= prev.reasoning
    }
    fn saturating_sub(self, prev: Self) -> Self {
        Self {
            input: self.input.saturating_sub(prev.input),
            cached: self.cached.saturating_sub(prev.cached),
            cache_write: self.cache_write.saturating_sub(prev.cache_write),
            output: self.output.saturating_sub(prev.output),
            reasoning: self.reasoning.saturating_sub(prev.reasoning),
        }
    }
    fn to_counter(self) -> Option<UsageCounter> {
        let cached = self.cached.min(self.input);
        let cache_write = self.cache_write.min(self.input.saturating_sub(cached));
        let fresh = self.input.saturating_sub(cached).saturating_sub(cache_write);
        UsageCounter::new(fresh, self.output, cached, cache_write, self.reasoning)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SnapshotSignature {
    total: Option<RawUsage>,
    last: Option<RawUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ParentUsageEvent {
    pub total_sig: Option<RawUsage>,
    pub delta_sig: RawUsage,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub(super) struct RolloutMeta {
    pub thread_id: Option<String>,
    pub parent_id: Option<String>,
    pub ordinal: Option<u64>,
}

#[derive(Debug, Default)]
pub(super) struct CodexSourceIndex {
    /// Pre-indexed embedded filename UUID -> matching rollout paths (O(1) lookup).
    by_filename_uuid: HashMap<String, Vec<PathBuf>>,
    /// Files whose filenames do not contain a canonical 36-char UUID.
    non_uuid_files: Vec<PathBuf>,
    full_header_scan_done: bool,
    by_thread: HashMap<String, Vec<PathBuf>>,
    meta_by_path: HashMap<PathBuf, RolloutMeta>,
    timeline_cache: HashMap<PathBuf, Vec<ParentUsageEvent>>,
}

impl CodexSourceIndex {
    pub(super) fn build(files: &[PathBuf]) -> Self {
        let mut by_filename_uuid: HashMap<String, Vec<PathBuf>> = HashMap::with_capacity(files.len());
        let mut non_uuid_files = Vec::new();
        for path in files {
            if let Some(uuid) = extract_filename_uuid(path) {
                by_filename_uuid.entry(uuid).or_default().push(path.clone());
            } else {
                non_uuid_files.push(path.clone());
            }
        }
        Self { by_filename_uuid, non_uuid_files, ..Self::default() }
    }

    fn meta_for(&mut self, path: &Path) -> RolloutMeta {
        if let Some(meta) = self.meta_by_path.get(path) {
            return meta.clone();
        }
        let meta = read_rollout_meta(path);
        self.meta_by_path.insert(path.to_path_buf(), meta.clone());
        meta
    }

    fn ensure_full_header_scan(&mut self) {
        if self.full_header_scan_done {
            return;
        }
        self.full_header_scan_done = true;
        let paths = self.non_uuid_files.clone();
        for path in paths {
            let meta = self.meta_for(&path);
            if let Some(tid) = meta.thread_id {
                let entry = self.by_thread.entry(tid).or_default();
                if !entry.contains(&path) {
                    entry.push(path);
                }
            }
        }
        for paths in self.by_thread.values_mut() {
            paths.sort_by(|l, r| {
                self.meta_by_path.get(l).and_then(|m| m.ordinal)
                    .cmp(&self.meta_by_path.get(r).and_then(|m| m.ordinal))
                    .then_with(|| l.cmp(r))
            });
        }
    }

    fn filename_matches_count(&self, thread_id: &str) -> usize {
        if let Some(paths) = self.by_filename_uuid.get(thread_id) {
            return paths.len();
        }
        self.non_uuid_files
            .iter()
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(thread_id)))
            .count()
    }

    fn find_paths_for_thread(&mut self, thread_id: &str) -> Vec<PathBuf> {
        if let Some(cached) = self.by_thread.get(thread_id) {
            return cached.clone();
        }
        let mut matches = self.by_filename_uuid.get(thread_id).cloned().unwrap_or_else(|| {
            self.non_uuid_files
                .iter()
                .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(thread_id)))
                .cloned()
                .collect()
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
        let mut ancestors = Vec::new();
        if let Some(parent_id) = &meta.parent_id {
            for p in self.find_paths_for_thread(parent_id) {
                if p != path {
                    ancestors.push(p);
                }
            }
        }
        if let Some(thread_id) = &meta.thread_id {
            if self.filename_matches_count(thread_id) > 1 || self.full_header_scan_done {
                for sibling in self.find_paths_for_thread(thread_id) {
                    if sibling == path {
                        break;
                    }
                    if !ancestors.contains(&sibling) {
                        ancestors.push(sibling);
                    }
                }
            }
        }
        ancestors
    }

    fn events_for_path(&mut self, path: &Path) -> &[ParentUsageEvent] {
        if !self.timeline_cache.contains_key(path) {
            let events = parse_rollout_events(path)
                .unwrap_or_default()
                .into_iter()
                .map(|e| ParentUsageEvent {
                    total_sig: e.total_sig,
                    delta_sig: e.raw_delta,
                    timestamp_ms: e.time.timestamp_millis(),
                })
                .collect();
            self.timeline_cache.insert(path.to_path_buf(), events);
        }
        self.timeline_cache.get(path).map(Vec::as_slice).unwrap_or(&[])
    }
}

fn extract_filename_uuid(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let b = name.as_bytes();
    (0..=b.len().checked_sub(36)?).rev().find_map(|i| {
        b[i..i + 36].iter().enumerate().all(|(k, &c)| match k { 8 | 13 | 18 | 23 => c == b'-', _ => c.is_ascii_hexdigit() })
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
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".jsonl") || n.ends_with(".jsonl.zst"))
        });
        for path in found {
            let logical = logical_filename(&path);
            let uncompressed = !is_zstd_path(&path);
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
    } else {
        &tail
    };
    sanitize_model_name(stripped)
}

fn read_rollout_meta(path: &Path) -> RolloutMeta {
    let Ok(mut reader) = open_jsonl_reader(path) else { return RolloutMeta::default() };
    let mut buf = Vec::with_capacity(1024);
    for _ in 0..32 {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
            break;
        }
        if buf.len() > MAX_JSON_LINE_BYTES || !bytes_contains(&buf, b"session_meta") {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(&buf) else { continue };
        if value.get("type").and_then(Value::as_str) != Some("session_meta") {
            continue;
        }
        let Some(payload) = value.get("payload").and_then(Value::as_object) else { continue };
        let thread_id = string_field(payload, &["id", "thread_id"]);
        let parent_id = string_field(payload, &["forked_from_id"]).or_else(|| {
            payload.get("source")
                .and_then(|s| s.pointer("/subagent/thread_spawn/parent_thread_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        return RolloutMeta { thread_id, parent_id, ordinal: payload.get("ordinal").and_then(Value::as_u64) };
    }
    RolloutMeta::default()
}

fn parse_raw_usage(map: &Map<String, Value>) -> Option<RawUsage> {
    let input = first_counter(map, &["input_tokens", "inputTokens", "prompt_tokens"]);
    let output = first_counter(map, &["output_tokens", "outputTokens", "completion_tokens"]);
    let cached = first_counter(map, &["cached_input_tokens", "cache_read_input_tokens", "cachedInputTokens", "cacheReadTokens"]);
    let cache_write = first_counter(map, &["cache_write_input_tokens", "cache_creation_input_tokens", "cacheWriteInputTokens", "cacheCreationTokens"]);
    let reasoning = first_counter(map, &["reasoning_output_tokens", "reasoningOutputTokens", "reasoning_tokens"]);
    if input.is_none() && output.is_none() && cached.is_none() && cache_write.is_none() && reasoning.is_none() {
        return None;
    }
    Some(RawUsage {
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
    let norm = normalize_codex_model(&raw);
    (!norm.is_empty()).then_some(norm)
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
        Some(prev) if total.monotonic_ge(prev) => {
            let d = total.saturating_sub(prev);
            (!d.is_zero()).then_some(d)
        }
        None if !total.is_zero() => Some(total),
        _ => None,
    }
}

pub(super) fn parse_rollout_events(path: &Path) -> Result<Vec<ParsedCodexEvent>, ()> {
    let mut events = Vec::new();
    let mut current_model: Option<String> = None;
    let mut pending_usage_record: Option<RawUsage> = None;
    let mut last_sig_by_lane: HashMap<String, SnapshotSignature> = HashMap::new();
    let mut previous_sig: Option<SnapshotSignature> = None;
    let mut previous_totals: Option<RawUsage> = None;

    for_each_jsonl_value(
        path,
        &[b"token_count", b"turn_context", b"thread_settings_applied", b"token_usage_record"],
        |_, value| {
            if let Some(m) = model_from_record(&value) {
                current_model = Some(m);
            }
            let Some(payload) = value.get("payload").and_then(Value::as_object) else { return };
            match payload.get("type").and_then(Value::as_str) {
                Some("token_usage_record") => {
                    let raw = payload.get("token_usage").or_else(|| payload.get("usage"))
                        .and_then(Value::as_object).and_then(parse_raw_usage)
                        .or_else(|| parse_raw_usage(payload));
                    if let Some(rec) = raw.filter(|r| !r.is_zero()) {
                        pending_usage_record = Some(rec);
                    }
                }
                Some("token_count") => {
                    let info = payload.get("info").and_then(Value::as_object);
                    let total_usage = info.and_then(|i| i.get("total_token_usage")).and_then(Value::as_object).and_then(parse_raw_usage);
                    let last_usage = info.and_then(|i| i.get("last_token_usage")).and_then(Value::as_object).and_then(parse_raw_usage);
                    let fallback_usage = payload.get("usage").and_then(Value::as_object).and_then(parse_raw_usage);
                    if total_usage.is_none() && last_usage.is_none() && fallback_usage.is_none() {
                        return;
                    }
                    let lane = payload.get("rate_limits").and_then(|r| r.get("limit_id")).and_then(Value::as_str).unwrap_or("").to_string();
                    let sig = SnapshotSignature { total: total_usage, last: last_usage.or(fallback_usage) };
                    if last_sig_by_lane.get(&lane) == Some(&sig) || previous_sig == Some(sig) {
                        return;
                    }
                    last_sig_by_lane.insert(lane, sig);
                    previous_sig = Some(sig);

                    let delta = if let Some(last) = last_usage.filter(|u| !u.is_zero()) {
                        pending_usage_record = None;
                        Some(last)
                    } else if last_usage.is_some_and(RawUsage::is_zero) {
                        pending_usage_record.take().or_else(|| total_usage.and_then(|t| diff_totals(t, previous_totals)))
                    } else if let Some(total) = total_usage {
                        pending_usage_record = None;
                        diff_totals(total, previous_totals)
                    } else {
                        pending_usage_record = None;
                        fallback_usage.filter(|u| !u.is_zero())
                    };
                    if let Some(total) = total_usage {
                        previous_totals = Some(total);
                    }
                    let Some(raw_delta) = delta.filter(|u| !u.is_zero()) else { return };
                    let Some(counter) = raw_delta.to_counter() else { return };
                    let Some(time) = sample_time(&value, path) else { return };
                    let model = model_from_record(&value)
                        .or_else(|| info.and_then(|i| i.get("last_token_usage")).and_then(Value::as_object).and_then(|u| string_field(u, &["model", "modelName"])).map(|m| normalize_codex_model(&m)))
                        .or_else(|| current_model.clone());
                    events.push(ParsedCodexEvent { time, model, total_sig: total_usage, raw_delta, counter });
                }
                _ => {}
            }
        },
    )?;
    Ok(events)
}

fn strip_replayed_prefix(child_events: Vec<ParsedCodexEvent>, ancestors: &[&[ParentUsageEvent]]) -> Vec<ParsedCodexEvent> {
    if child_events.is_empty() || ancestors.is_empty() {
        return child_events;
    }
    let matches = |p: &ParentUsageEvent, c: &ParsedCodexEvent| {
        p.delta_sig == c.raw_delta && match (p.total_sig, c.total_sig) { (Some(a), Some(b)) => a == b, _ => true }
    };
    let mut max_prefix = 0usize;
    for parent in ancestors {
        for start in 0..parent.len() {
            if !matches(&parent[start], &child_events[0]) {
                continue;
            }
            let mut m = 1usize;
            while m < child_events.len() && start + m < parent.len() && matches(&parent[start + m], &child_events[m]) {
                m += 1;
            }
            max_prefix = max_prefix.max(m);
        }
    }
    child_events.into_iter().skip(max_prefix).collect()
}

pub(super) fn apply_parsed_events(
    path: &Path,
    events: Vec<ParsedCodexEvent>,
    ctx: &mut SourceSyncContext,
    delta: &mut FileDelta,
) {
    let events = if let Some(index) = ctx.codex_index.as_mut() {
        index.timeline_cache.entry(path.to_path_buf()).or_insert_with(|| {
            events.iter().map(|e| ParentUsageEvent {
                total_sig: e.total_sig, delta_sig: e.raw_delta, timestamp_ms: e.time.timestamp_millis(),
            }).collect()
        });
        let ancestors = index.ancestor_paths(path);
        if ancestors.is_empty() {
            events
        } else {
            let timelines: Vec<Vec<ParentUsageEvent>> = ancestors.iter().map(|a| index.events_for_path(a).to_vec()).collect();
            let refs: Vec<&[ParentUsageEvent]> = timelines.iter().map(Vec::as_slice).collect();
            strip_replayed_prefix(events, &refs)
        }
    } else {
        events
    };
    for event in events {
        record_sample(delta, event.time, event.model, event.counter);
    }
}

pub(super) fn read_file(path: &Path, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    let events = parse_rollout_events(path)?;
    apply_parsed_events(path, events, ctx, delta);
    Ok(())
}

#[cfg(test)]
pub(super) fn extract_single_token_count(value: &Value) -> Option<(UsageCounter, Option<String>)> {
    let payload = value.get("payload")?.as_object()?;
    if payload.get("type").and_then(Value::as_str) != Some("token_count") {
        return None;
    }
    let usage = payload.get("info").and_then(Value::as_object)
        .and_then(|o| o.get("last_token_usage").or_else(|| o.get("total_token_usage")).and_then(Value::as_object))
        .or_else(|| payload.get("usage").and_then(Value::as_object))?;
    let counter = parse_raw_usage(usage)?.to_counter()?;
    let model = model_from_record(value)
        .or_else(|| string_field(usage, &["model", "modelName"]).map(|m| normalize_codex_model(&m)));
    Some((counter, model))
}
