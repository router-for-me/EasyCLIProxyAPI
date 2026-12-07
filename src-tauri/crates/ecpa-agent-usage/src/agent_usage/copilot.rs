use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{
    collect_named_from_roots, env_path, first_counter, for_each_jsonl_value, has_ext, model_opt,
    record_flat_usage, record_sample, sample_time, string_field, FileDelta, UsageCounter,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![env_path("COPILOT_HOME").unwrap_or_else(|| home.join(".copilot")).join("session-state")];
    if let Some(app_data) = env_path("APPDATA") {
        roots.push(app_data.join("GitHub Copilot/session-state"));
    }
    collect_named_from_roots(roots, "events.jsonl")
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    if !has_ext(path, "jsonl") {
        return Ok(());
    }
    let (mut seen_ids, mut seen_seqs) = (HashSet::new(), HashSet::new());
    for_each_jsonl_value(path, &[b"usage"], |_, event| {
        let Some(obj) = event.as_object() else { return };
        match obj.get("type").and_then(Value::as_str) {
            Some("session.usage_record") => {
                let Some(usage) = event.pointer("/data/usage").and_then(Value::as_object) else { return };
                if let Some(id) = obj.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    if !seen_ids.insert(id.to_string()) { return; }
                } else if let Some(seq) = event.pointer("/data/usage/accounting/sequence").and_then(Value::as_u64) {
                    if !seen_seqs.insert(seq) { return; }
                }
                let detail = |kind: &str| -> Option<u64> {
                    let details = usage.get("copilotUsage")?.get("tokenDetails")?.as_array()?;
                    let (mut sum, mut found) = (0u64, false);
                    for item in details {
                        if item.get("tokenType").and_then(Value::as_str) == Some(kind) {
                            if let Some(c) = item.get("tokenCount").and_then(Value::as_u64) {
                                sum = sum.saturating_add(c);
                                found = true;
                            }
                        }
                    }
                    found.then_some(sum)
                };
                let raw_in = first_counter(usage, &["inputTokens", "input_tokens"]).unwrap_or(0);
                let cache_read = detail("cache_read").unwrap_or_else(|| first_counter(usage, &["cacheReadTokens", "cache_read_tokens"]).unwrap_or(0));
                let cache_write = detail("cache_write").unwrap_or_else(|| {
                    first_counter(usage, &["cacheWriteTokens", "cache_write_tokens", "cacheCreationTokens", "cache_creation_tokens"]).unwrap_or(0)
                });
                let fresh_in = detail("input").unwrap_or_else(|| {
                    let cr = cache_read.min(raw_in);
                    let cw = cache_write.min(raw_in.saturating_sub(cr));
                    raw_in.saturating_sub(cr).saturating_sub(cw)
                });
                let output = detail("output").unwrap_or_else(|| first_counter(usage, &["outputTokens", "output_tokens"]).unwrap_or(0));
                let Some(counter) = UsageCounter::new(fresh_in, output, cache_read, cache_write, 0) else { return };
                let Some(time) = sample_time(&event, path) else { return };
                let model = model_opt(
                    string_field(usage, &["model", "modelName"])
                        .or_else(|| event.get("data").and_then(Value::as_object).and_then(|d| string_field(d, &["model", "modelName"]))),
                );
                record_sample(delta, time, model, counter);
            }
            None => record_flat_usage(&event, path, delta, false, false, false),
            Some(_) => {}
        }
    })
}
