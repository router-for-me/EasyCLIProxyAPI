use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{
    collect_named_from_roots, env_path, for_each_jsonl_value, local_from_epoch_ms, record_sample,
    sample_time, sanitize_model_name, FileDelta, UsageCounter,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let base = env_path("GROK_HOME").unwrap_or_else(|| home.join(".grok"));
    collect_named_from_roots([base.join("sessions"), base.join("archived_sessions")], "updates.jsonl")
}

fn parse_counters(value: &Value, event_partial: bool) -> Option<UsageCounter> {
    let get = |k: &str| value.get(k).and_then(Value::as_u64).unwrap_or(0);
    let raw_input = get("inputTokens");
    let cached = get("cachedReadTokens").min(raw_input);
    let cost_ticks = get("costUsdTicks");
    let is_partial = event_partial || value.get("costIsPartial").and_then(Value::as_bool).unwrap_or(false);
    let cost = (cost_ticks > 0 && !is_partial).then(|| cost_ticks as f64 / 10_000_000_000.0);
    UsageCounter::new(raw_input.saturating_sub(cached), get("outputTokens"), cached, 0, get("reasoningTokens"))
        .map(|c| c.with_cost(cost))
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let session_id = path.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).unwrap_or("unknown").to_string();
    let mut seen_turns = HashSet::new();
    for_each_jsonl_value(path, &[b"_x.ai/session/update"], |_, record| {
        if record.get("method").and_then(Value::as_str) != Some("_x.ai/session/update") {
            return;
        }
        let Some(update) = record.pointer("/params/update") else { return };
        if update.get("sessionUpdate").and_then(Value::as_str).is_some_and(|k| k != "turn_completed") {
            return;
        }
        let Some(usage) = update.get("usage").filter(|u| u.is_object()) else { return };
        let time = record.get("timestamp").and_then(|ts| {
            ts.as_i64().and_then(|n| local_from_epoch_ms(if n > 100_000_000_000 { n } else { n.saturating_mul(1000) }))
                .or_else(|| ts.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&chrono::Local)))
        }).or_else(|| sample_time(&record, path));
        let Some(time) = time else { return };
        let prompt_id = update.get("prompt_id").or_else(|| update.get("promptId")).and_then(Value::as_str).unwrap_or("");
        let event_partial = usage.get("costIsPartial").and_then(Value::as_bool).unwrap_or(false);

        if let Some(model_map) = usage.get("modelUsage").and_then(Value::as_object) {
            let mut entries: Vec<(&String, &Value)> = model_map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            for (model_raw, counters) in entries {
                if !prompt_id.is_empty() && !seen_turns.insert(format!("{session_id}:{prompt_id}:{model_raw}")) {
                    continue;
                }
                if let Some(counter) = parse_counters(counters, event_partial) {
                    record_sample(delta, time, Some(sanitize_model_name(model_raw)).filter(|m| !m.is_empty()), counter);
                }
            }
        } else if prompt_id.is_empty() || seen_turns.insert(format!("{session_id}:{prompt_id}:__top__")) {
            if let Some(counter) = parse_counters(usage, event_partial) {
                record_sample(delta, time, None, counter);
            }
        }
    })
}
