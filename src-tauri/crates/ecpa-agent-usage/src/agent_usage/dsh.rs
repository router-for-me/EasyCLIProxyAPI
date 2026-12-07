use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use super::zstd_frames::is_zstd_path;
use super::{
    collect_files_under, env_path, first_counter, for_each_jsonl_value, local_from_epoch_ms,
    record_sample, sample_time, sanitize_model_name, FileDelta, SourceSyncContext, UsageCounter,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let sessions_root = env_path("DSH_HOME").unwrap_or_else(|| home.join(".dsh")).join("sessions");
    let mut raw = Vec::new();
    collect_files_under(&sessions_root, &mut raw, &|p| {
        p.file_name().and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("session.") && (n.ends_with(".jsonl") || n.ends_with(".jsonl.zstd")))
    });
    let mut best: BTreeMap<PathBuf, (bool, PathBuf)> = BTreeMap::new();
    for path in raw {
        let key = path.file_name().and_then(|n| n.to_str())
            .map_or_else(|| path.clone(), |n| path.with_file_name(n.strip_suffix(".zstd").unwrap_or(n)));
        let uncompressed = !is_zstd_path(&path);
        if !best.get(&key).is_some_and(|(pu, _)| *pu >= uncompressed) {
            best.insert(key, (uncompressed, path));
        }
    }
    best.into_values().map(|(_, p)| p).collect()
}

pub(super) fn read_file(path: &Path, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    let mut file_seen = HashSet::new();
    for_each_jsonl_value(path, &[b"assistant/message"], |_, value| {
        if value.get("type").and_then(Value::as_str) != Some("assistant/message") {
            return;
        }
        let Some(data) = value.get("data").and_then(Value::as_object) else { return };
        let Some(usage) = data.get("usage").and_then(Value::as_object) else { return };
        let input = first_counter(usage, &["inputTokens", "input_tokens"]).unwrap_or(0);
        let output = first_counter(usage, &["outputTokens", "output_tokens"]).unwrap_or(0);
        let cache_read = first_counter(usage, &["cacheReadTokens", "cache_read_tokens"]).unwrap_or(0);
        let cache_write = first_counter(usage, &["cacheWriteTokens", "cache_write_tokens"]).unwrap_or(0);
        let reasoning = first_counter(usage, &["reasoningTokens", "reasoning_tokens"]).unwrap_or(0);
        let Some(counter) = UsageCounter::new(input, output, cache_read, cache_write, reasoning) else { return };

        if let Some(msg_id) = data.get("message").and_then(|m| m.get("id")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let dedup_id = format!("dsh:{msg_id}");
            if !file_seen.insert(dedup_id.clone()) || !ctx.seen_ids.insert(dedup_id.clone()) {
                return;
            }
            delta.claimed_ids.push(dedup_id);
        }
        let Some(time) = value.get("time").and_then(Value::as_i64).and_then(local_from_epoch_ms).or_else(|| sample_time(&value, path)) else {
            return;
        };
        let model = data.get("message")
            .and_then(|m| m.pointer("/source/model").or_else(|| m.get("model")).and_then(Value::as_str))
            .or_else(|| data.get("model").and_then(Value::as_str))
            .map(|raw| {
                let stripped = match raw.trim().split_once(':') {
                    Some((_, m)) if !m.trim().is_empty() => m.trim(),
                    _ => raw.trim(),
                };
                sanitize_model_name(stripped)
            })
            .filter(|m| !m.is_empty());
        record_sample(delta, time, model, counter);
    })
}
