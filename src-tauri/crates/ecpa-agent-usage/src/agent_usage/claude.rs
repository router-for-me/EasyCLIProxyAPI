use chrono::{DateTime, Local};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{
    claim_dedup_id, collect_ext_from_roots, env_path, extract_standard_tokens, first_counter,
    for_each_jsonl_value, model_opt, record_sample, sample_time, string_field, FileDelta,
    SourceSyncContext, UsageCounter,
};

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
    for_each_jsonl_value(path, &[b"usage"], |line_index, value| {
        let Some((counter, model, message_id, has_stop_reason)) = extract_message_usage(&value) else { return };
        let Some(time) = sample_time(&value, path) else { return };
        let cand = ClaudeCandidate { has_stop_reason, output_tokens: counter.output_tokens, line_index, model, counter, time, message_id: message_id.clone() };
        if let Some(id) = message_id {
            if !keyed.get(&id).is_some_and(|e| (e.has_stop_reason, e.output_tokens, e.line_index) >= (cand.has_stop_reason, cand.output_tokens, cand.line_index)) {
                keyed.insert(id, cand);
            }
        } else { unkeyed.push(cand); }
    })?;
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
