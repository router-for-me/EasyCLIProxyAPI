use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use super::zstd_frames::is_zstd_path;
use super::{
    claim_dedup_id, collect_files_under, env_path, estimated_latency_ms, extract_standard_tokens,
    file_name_str, for_each_jsonl_value, record_sample, sample_time, sanitize_opt, FileDelta,
    SourceSyncContext, UsageCounter,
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

fn step_key(data: &Map<String, Value>) -> (u64, u64) {
    (
        data.get("turn").and_then(Value::as_u64).unwrap_or(u64::MAX),
        data.get("step").and_then(Value::as_u64).unwrap_or(u64::MAX),
    )
}

pub(super) fn read_file(path: &Path, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    let mut step_starts: HashMap<(u64, u64), i64> = HashMap::new();
    for_each_jsonl_value(path, &[b"step/start", b"assistant/message"], |_, value| {
        match value.get("type").and_then(Value::as_str) {
            Some("step/start") => {
                if let (Some(data), Some(start_ms)) = (
                    value.get("data").and_then(Value::as_object),
                    value.get("time").and_then(Value::as_i64),
                ) {
                    step_starts.insert(step_key(data), start_ms);
                }
            }
            Some("assistant/message") => {
                let Some(data) = value.get("data").and_then(Value::as_object) else { return };
                let Some(usage) = data.get("usage").and_then(Value::as_object) else { return };
                let (input, output, cache_read, cache_write, reasoning) = extract_standard_tokens(usage);
                let Some(mut counter) = UsageCounter::new(input, output, cache_read, cache_write, reasoning) else { return };
                let key = step_key(data);
                let step_start = step_starts.remove(&key);
                if let Some(msg_id) = data.get("message").and_then(|m| m["id"].as_str()).filter(|s| !s.is_empty()) {
                    if !claim_dedup_id(ctx, delta, format!("dsh:{msg_id}")) { return; }
                }
                let Some(time) = sample_time(&value, path) else { return };
                let latency_ms = step_start
                    .zip(value.get("time").and_then(Value::as_i64))
                    .and_then(|(start_ms, end_ms)| estimated_latency_ms(start_ms, end_ms));
                counter = counter.with_estimated_latency_ms(latency_ms);
                let model = data.get("message")
                    .and_then(|m| m.pointer("/source/model").or_else(|| m.get("model")).and_then(Value::as_str))
                    .or_else(|| data.get("model").and_then(Value::as_str))
                    .and_then(|raw| sanitize_opt(match raw.trim().split_once(':') { Some((_, m)) if !m.trim().is_empty() => m.trim(), _ => raw.trim() }));
                record_sample(delta, time, model, counter);
            }
            _ => {}
        }
    })
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use crate::agent_usage::add_counter;
    use chrono::{Local, TimeZone};
    use serde_json::json;
    use std::fs;

    #[test]
    fn extracts_step_start_to_assistant_message_latency_across_zstd_frames() {
        let t0 = Local.with_ymd_and_hms(2026, 10, 29, 16, 0, 0).unwrap().timestamp_millis();
        let frame1 = format!(
            "{}\n{}\n",
            json!({"type": "step/start", "seq": 1, "time": t0, "data": {"turn": 1, "step": 1}}),
            json!({
                "type": "assistant/message",
                "seq": 2,
                "time": t0 + 4200,
                "data": {
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "m1", "source": {"model": "global:deepseek-v4.1-flash"}},
                    "usage": {"inputTokens": 1895, "outputTokens": 561, "cacheReadTokens": 8704, "cacheWriteTokens": 0},
                    "stream": [{"type": "chunk", "time": t0 + 600, "chunk": {"type": "block-start", "index": 0}}]
                }
            })
        );
        // Step (1, 2): below 1000ms guard (600ms), plus a message without matching step/start
        let frame2 = format!(
            "{}\n{}\n{}\n",
            json!({"type": "step/start", "seq": 3, "time": t0 + 10_000, "data": {"turn": 1, "step": 2}}),
            json!({
                "type": "assistant/message",
                "seq": 4,
                "time": t0 + 10_600,
                "data": {
                    "turn": 1,
                    "step": 2,
                    "message": {"id": "m2", "source": {"model": "deepseek-flash"}},
                    "usage": {"inputTokens": 200, "outputTokens": 250, "cacheReadTokens": 0, "cacheWriteTokens": 0}
                }
            }),
            json!({
                "type": "assistant/message",
                "seq": 5,
                "time": t0 + 20_000,
                "data": {
                    "turn": 1,
                    "step": 1,
                    "message": {"id": "m3", "source": {"model": "deepseek-flash"}},
                    "usage": {"inputTokens": 200, "outputTokens": 300, "cacheReadTokens": 0, "cacheWriteTokens": 0}
                }
            })
        );

        let dir = std::env::temp_dir()
            .join("ecpa-agent-usage-tests")
            .join(format!("dsh-speed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.v4.jsonl.zstd");
        let blob = [
            zstd::stream::encode_all(frame1.as_bytes(), 1).unwrap(),
            zstd::stream::encode_all(frame2.as_bytes(), 1).unwrap(),
        ]
        .concat();
        fs::write(&path, blob).unwrap();

        let mut ctx = SourceSyncContext::default();
        let mut delta = FileDelta::default();
        read_file(&path, &mut ctx, &mut delta).unwrap();
        let _ = fs::remove_dir_all(&dir);

        let mut total = UsageCounter::default();
        for c in delta.daily.values() {
            add_counter(&mut total, c);
        }
        assert_eq!(total.output_tokens, 561 + 250 + 300);
        assert_eq!(total.samples, 3);
        assert_eq!((total.speed_output_tokens, total.speed_generation_ms), (0, 0));
        // Uses full step/start -> assistant/message delta (4200ms), not stream delta (3600ms),
        // and does not reuse consumed (1, 1) step/start for m3.
        assert_eq!((total.est_speed_output_tokens, total.est_speed_duration_ms), (561, 4200));
    }
}
