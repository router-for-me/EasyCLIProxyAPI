use chrono::{DateTime, Local};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{
    bytes_contains, claim_dedup_id, collect_ext_from_roots, env_path, estimated_latency_ms,
    extract_standard_tokens, first_counter, for_each_jsonl_bytes, model_opt, parse_timestamp_value,
    record_sample, sample_time, string_field, FileDelta, SourceSyncContext, UsageCounter,
};

const MAX_CHAIN_HOPS: usize = 32;

struct ChainNode {
    parent: Option<String>,
    timestamp_ms: Option<i64>,
    is_attachment: bool,
}

struct MessageTiming {
    first_parent: Option<String>,
    request_ref: Option<String>,
    starts_at_first_block: bool,
    end_ms: Option<i64>,
}

#[derive(Deserialize)]
struct ClaudeMetaLine {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(rename = "parentUuid", default)]
    parent_uuid: Option<String>,
    #[serde(rename = "requestRef", default)]
    request_ref: Option<String>,
    #[serde(rename = "apiBlockIndex", default)]
    api_block_index: Option<u64>,
    #[serde(default)]
    timestamp: Option<Value>,
    #[serde(default)]
    message: Option<Value>,
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn record_timing_meta(
    chain: &mut HashMap<String, ChainNode>,
    api_requests: &mut HashMap<String, i64>,
    timings: &mut HashMap<String, MessageTiming>,
    kind: Option<&str>,
    id: Option<&str>,
    uuid: Option<&str>,
    parent_uuid: Option<&str>,
    request_ref: Option<&str>,
    api_block_index: Option<u64>,
    timestamp_ms: Option<i64>,
    msg_id: Option<&str>,
) {
    if let Some(u) = non_empty_trimmed(uuid) {
        chain.insert(u, ChainNode {
            parent: non_empty_trimmed(parent_uuid),
            timestamp_ms,
            is_attachment: kind == Some("attachment"),
        });
    }
    if kind == Some("api-request") {
        if let (Some(req_id), Some(sent_ms)) = (non_empty_trimmed(id), timestamp_ms) {
            api_requests.insert(req_id, sent_ms);
        }
    }
    if kind == Some("assistant") {
        if let Some(mid) = non_empty_trimmed(msg_id) {
            let entry = timings.entry(mid).or_insert_with(|| MessageTiming {
                first_parent: non_empty_trimmed(parent_uuid),
                request_ref: non_empty_trimmed(request_ref),
                starts_at_first_block: api_block_index.is_none_or(|idx| idx == 0),
                end_ms: None,
            });
            entry.end_ms = entry.end_ms.max(timestamp_ms);
        }
    }
}

fn resolve_chain_start_ms(chain: &HashMap<String, ChainNode>, first_parent: Option<&str>) -> Option<i64> {
    let mut cursor = first_parent?;
    for _ in 0..MAX_CHAIN_HOPS {
        let node = chain.get(cursor)?;
        if !node.is_attachment {
            return node.timestamp_ms;
        }
        cursor = node.parent.as_deref()?;
    }
    None
}

fn resolve_request_latency_ms(
    chain: &HashMap<String, ChainNode>,
    api_requests: &HashMap<String, i64>,
    timing: &MessageTiming,
) -> Option<u64> {
    if !timing.starts_at_first_block { return None; }
    let end_ms = timing.end_ms?;
    let chain_start = resolve_chain_start_ms(chain, timing.first_parent.as_deref());
    let sent_ms = timing.request_ref.as_deref().and_then(|id| api_requests.get(id).copied());
    let start_ms = match (chain_start, sent_ms) {
        (Some(c), Some(s)) => Some(c.max(s)),
        (c, s) => c.or(s),
    }?;
    estimated_latency_ms(start_ms, end_ms)
}

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![home.join(".claude/projects"), home.join(".config/claude/projects")];
    if let Some(custom) = env_path("CLAUDE_CONFIG_DIR") { roots.push(custom.join("projects")); }
    collect_ext_from_roots(roots, "jsonl")
}

pub(super) struct ClaudeCandidate {
    has_stop_reason: bool,
    output_tokens: u64,
    line_index: usize,
    model: Option<String>,
    counter: UsageCounter,
    time: DateTime<Local>,
    message_id: Option<String>,
}

pub(super) fn extract_message_usage(value: &Value) -> Option<(UsageCounter, Option<String>, Option<String>, bool)> {
    let obj = value.as_object()?;
    if obj.get("type").and_then(Value::as_str).is_some_and(|k| k != "assistant") { return None; }
    let container = match obj.get("message").and_then(Value::as_object) {
        Some(m) => m,
        None if !obj.contains_key("type") => obj,
        None => return None,
    };
    let usage = container.get("usage").and_then(Value::as_object)?;
    let (input, output, cache_read, cache_creation, _) = extract_standard_tokens(usage);
    let cc_1h = usage.get("cache_creation").and_then(Value::as_object).and_then(|cc| first_counter(cc, &["ephemeral_1h_input_tokens"])).unwrap_or(0);
    let counter = UsageCounter::new(input, output, cache_read, cache_creation, 0)?.with_1h(cc_1h);
    let has_stop_reason = container.get("stop_reason").is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()));
    Some((counter, model_opt(string_field(container, &["model", "modelName"])), string_field(container, &["id"]), has_stop_reason))
}

pub(super) fn parse_file_candidates(path: &Path) -> Result<Vec<ClaudeCandidate>, ()> {
    let (mut keyed, mut unkeyed) = (HashMap::<String, ClaudeCandidate>::new(), Vec::new());
    let (mut chain, mut api_requests, mut timings) = (HashMap::new(), HashMap::new(), HashMap::new());
    for_each_jsonl_bytes(path, &[b"usage", b"\"uuid\"", b"api-request", b"\"assistant\""], |line_index, bytes| {
        if bytes_contains(bytes, b"usage") {
            let Ok(value) = serde_json::from_slice::<Value>(bytes) else { return };
            let ts_ms = value.get("timestamp").and_then(parse_timestamp_value).map(|dt| dt.timestamp_millis());
            record_timing_meta(
                &mut chain,
                &mut api_requests,
                &mut timings,
                value.get("type").and_then(Value::as_str),
                value.get("id").and_then(Value::as_str),
                value.get("uuid").and_then(Value::as_str),
                value.get("parentUuid").and_then(Value::as_str),
                value.get("requestRef").and_then(Value::as_str),
                value.get("apiBlockIndex").and_then(Value::as_u64),
                ts_ms,
                value.pointer("/message/id").and_then(Value::as_str),
            );
            let Some((counter, model, message_id, has_stop_reason)) = extract_message_usage(&value) else { return };
            let Some(time) = sample_time(&value, path) else { return };
            let cand = ClaudeCandidate { has_stop_reason, output_tokens: counter.output_tokens, line_index, model, counter, time, message_id: message_id.clone() };
            if let Some(id) = message_id {
                if !keyed.get(&id).is_some_and(|e| (e.has_stop_reason, e.output_tokens, e.line_index) >= (cand.has_stop_reason, cand.output_tokens, cand.line_index)) {
                    keyed.insert(id, cand);
                }
            } else { unkeyed.push(cand); }
        } else if let Ok(meta) = serde_json::from_slice::<ClaudeMetaLine>(bytes) {
            let ts_ms = meta.timestamp.as_ref().and_then(parse_timestamp_value).map(|dt| dt.timestamp_millis());
            record_timing_meta(
                &mut chain,
                &mut api_requests,
                &mut timings,
                meta.kind.as_deref(),
                meta.id.as_deref(),
                meta.uuid.as_deref(),
                meta.parent_uuid.as_deref(),
                meta.request_ref.as_deref(),
                meta.api_block_index,
                ts_ms,
                meta.message.as_ref().and_then(|m| m.get("id")).and_then(Value::as_str),
            );
        }
    })?;
    for (msg_id, cand) in &mut keyed {
        if cand.has_stop_reason {
            if let Some(timing) = timings.get(msg_id) {
                let latency_ms = resolve_request_latency_ms(&chain, &api_requests, timing);
                cand.counter = std::mem::take(&mut cand.counter).with_estimated_latency_ms(latency_ms);
            }
        }
    }
    let mut entries: Vec<ClaudeCandidate> = keyed.into_values().chain(unkeyed).collect();
    entries.sort_by_key(|e| e.line_index);
    Ok(entries)
}

pub(super) fn apply_candidates(entries: Vec<ClaudeCandidate>, ctx: &mut SourceSyncContext, delta: &mut FileDelta) {
    for e in entries {
        if let Some(id) = e.message_id { if !claim_dedup_id(ctx, delta, format!("claude:{id}")) { continue; } }
        record_sample(delta, e.time, e.model, e.counter);
    }
}

pub(super) fn read_file(path: &Path, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    apply_candidates(parse_file_candidates(path)?, ctx, delta);
    Ok(())
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use serde_json::json;

    #[test]
    fn estimates_latency_from_parent_chain_skipping_attachments_and_prefers_later_api_request() {
        let dir = std::env::temp_dir().join(format!("ecpa-claude-speed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.jsonl");
        let base = Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap();
        let ts = |ms: i64| (base + Duration::milliseconds(ms)).to_rfc3339();

        let lines = [
            // Turn 1: user (t=0) -> attachment (t=5000, skipped) -> assistant block 0 (t=2000) -> block 1 (t=4000, stop_reason) => 4000ms
            json!({"type": "user", "uuid": "u1", "timestamp": ts(0), "message": {"role": "user", "content": "hi"}}),
            json!({"type": "attachment", "uuid": "att1", "parentUuid": "u1", "timestamp": ts(5_000)}),
            json!({"type": "assistant", "uuid": "a1-0", "parentUuid": "att1", "apiBlockIndex": 0, "timestamp": ts(2_000),
                "message": {"id": "msg_1", "model": "claude-sonnet-4-5", "usage": {"input_tokens": 500, "output_tokens": 80}}}),
            json!({"type": "assistant", "uuid": "a1-1", "parentUuid": "a1-0", "apiBlockIndex": 1, "timestamp": ts(4_000),
                "message": {"id": "msg_1", "model": "claude-sonnet-4-5", "stop_reason": "end_turn", "usage": {"input_tokens": 500, "output_tokens": 300}}}),
            // Turn 2: user (t=10_000), retry api-request (t=25_000), assistant (t=28_000) => max(10_000, 25_000) = 25_000 -> 3000ms
            json!({"type": "user", "uuid": "u2", "parentUuid": "a1-1", "timestamp": ts(10_000)}),
            json!({"type": "api-request", "id": "req_retry", "timestamp": ts(25_000)}),
            json!({"type": "assistant", "uuid": "a2-0", "parentUuid": "u2", "requestRef": "req_retry", "apiBlockIndex": 0, "timestamp": ts(28_000),
                "message": {"id": "msg_2", "model": "claude-sonnet-4-5", "stop_reason": "end_turn", "usage": {"input_tokens": 600, "output_tokens": 250}}}),
            // Turn 3: incomplete assistant (no stop_reason) -> tokens counted, but no speed estimate attached
            json!({"type": "user", "uuid": "u3", "parentUuid": "a2-0", "timestamp": ts(30_000)}),
            json!({"type": "assistant", "uuid": "a3-0", "parentUuid": "u3", "apiBlockIndex": 0, "timestamp": ts(35_000),
                "message": {"id": "msg_3", "model": "claude-sonnet-4-5", "usage": {"input_tokens": 200, "output": 240}}}),
            // Turn 4: intermediate non-object "message" node must not break parentUuid chain
            json!({"type": "user", "uuid": "u4", "parentUuid": "a3-0", "timestamp": ts(40_000), "message": "plain string user message"}),
            json!({"type": "assistant", "uuid": "a4-0", "parentUuid": "u4", "apiBlockIndex": 0, "timestamp": ts(42_500),
                "message": {"id": "msg_4", "model": "claude-sonnet-4-5", "stop_reason": "end_turn", "usage": {"input_tokens": 300, "output_tokens": 210}}}),
        ];
        std::fs::write(&path, lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();

        let (mut ctx, mut delta) = (SourceSyncContext::default(), FileDelta::default());
        read_file(&path, &mut ctx, &mut delta).unwrap();
        let c = delta.daily.get(&("2026-10-29".into(), "claude-sonnet-4-5".into())).unwrap();
        assert_eq!(c.output_tokens, 1_000);
        assert_eq!(c.est_speed_output_tokens, 760);
        assert_eq!(c.est_speed_duration_ms, 9_500);
        assert_eq!((c.speed_output_tokens, c.speed_generation_ms), (0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
