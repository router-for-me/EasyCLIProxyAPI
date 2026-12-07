use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::zstd_frames::is_zstd_path;
use super::{
    claim_dedup_id, collect_files_under, env_path, extract_standard_tokens, file_name_str,
    for_each_jsonl_value, record_sample, sample_time, sanitize_opt, FileDelta, SourceSyncContext,
    UsageCounter,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let root = env_path("DSH_HOME").unwrap_or_else(|| home.join(".dsh")).join("sessions");
    let mut raw = Vec::new();
    collect_files_under(&root, &mut raw, &|p| {
        file_name_str(p).is_some_and(|n| n.starts_with("session.") && (n.ends_with(".jsonl") || n.ends_with(".jsonl.zstd")))
    });
    let mut best: BTreeMap<PathBuf, (bool, PathBuf)> = BTreeMap::new();
    for path in raw {
        let key = file_name_str(&path).map_or_else(|| path.clone(), |n| path.with_file_name(n.strip_suffix(".zstd").unwrap_or(n)));
        let uncompressed = !is_zstd_path(&path);
        if !best.get(&key).is_some_and(|(pu, _)| *pu >= uncompressed) { best.insert(key, (uncompressed, path)); }
    }
    best.into_values().map(|(_, p)| p).collect()
}

pub(super) fn read_file(path: &Path, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    for_each_jsonl_value(path, &[b"assistant/message"], |_, value| {
        if value["type"] != "assistant/message" { return; }
        let Some(data) = value.get("data").and_then(Value::as_object) else { return };
        let Some(usage) = data.get("usage").and_then(Value::as_object) else { return };
        let (input, output, cache_read, cache_write, reasoning) = extract_standard_tokens(usage);
        let Some(counter) = UsageCounter::new(input, output, cache_read, cache_write, reasoning) else { return };
        if let Some(msg_id) = data.get("message").and_then(|m| m["id"].as_str()).filter(|s| !s.is_empty()) {
            if !claim_dedup_id(ctx, delta, format!("dsh:{msg_id}")) { return; }
        }
        let Some(time) = sample_time(&value, path) else { return };
        let model = data.get("message")
            .and_then(|m| m.pointer("/source/model").or_else(|| m.get("model")).and_then(Value::as_str))
            .or_else(|| data.get("model").and_then(Value::as_str))
            .and_then(|raw| sanitize_opt(match raw.trim().split_once(':') { Some((_, m)) if !m.trim().is_empty() => m.trim(), _ => raw.trim() }));
        record_sample(delta, time, model, counter);
    })
}
