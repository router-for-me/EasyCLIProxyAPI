use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{
    collect_named_from_roots, env_path, file_name_str, for_each_jsonl_value, record_sample,
    sample_time, sanitize_opt, FileDelta, UsageCounter,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let base = env_path("GROK_HOME").unwrap_or_else(|| home.join(".grok"));
    collect_named_from_roots([base.join("sessions"), base.join("archived_sessions")], "updates.jsonl")
}

fn parse_counters(value: &Value, event_partial: bool) -> Option<UsageCounter> {
    let get = |k: &str| value[k].as_u64().unwrap_or(0);
    let raw_in = get("inputTokens");
    let cached = get("cachedReadTokens").min(raw_in);
    let ticks = get("costUsdTicks");
    let partial = event_partial || value["costIsPartial"].as_bool().unwrap_or(false);
    let cost = (ticks > 0 && !partial).then(|| ticks as f64 / 10_000_000_000.0);
    UsageCounter::new(raw_in.saturating_sub(cached), get("outputTokens"), cached, 0, get("reasoningTokens"))
        .map(|c| c.with_cost(cost))
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let session_id = path.parent().and_then(file_name_str).unwrap_or("unknown").to_string();
    let mut seen_turns = HashSet::new();
    for_each_jsonl_value(path, &[b"_x.ai/session/update"], |_, rec| {
        if rec["method"] != "_x.ai/session/update" { return; }
        let Some(update) = rec.pointer("/params/update") else { return };
        if update["sessionUpdate"].as_str().is_some_and(|k| k != "turn_completed") { return; }
        let Some(usage) = update.get("usage").filter(|u| u.is_object()) else { return };
        let Some(time) = sample_time(&rec, path) else { return };
        let prompt_id = update["prompt_id"].as_str().or_else(|| update["promptId"].as_str()).unwrap_or("");
        let event_partial = usage["costIsPartial"].as_bool().unwrap_or(false);
        if let Some(model_map) = usage.get("modelUsage").and_then(Value::as_object) {
            let mut entries: Vec<_> = model_map.iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            for (model_raw, counters) in entries {
                if !prompt_id.is_empty() && !seen_turns.insert(format!("{session_id}:{prompt_id}:{model_raw}")) { continue; }
                if let Some(c) = parse_counters(counters, event_partial) { record_sample(delta, time, sanitize_opt(model_raw), c); }
            }
        } else if prompt_id.is_empty() || seen_turns.insert(format!("{session_id}:{prompt_id}:__top__")) {
            if let Some(c) = parse_counters(usage, event_partial) { record_sample(delta, time, None, c); }
        }
    })
}
