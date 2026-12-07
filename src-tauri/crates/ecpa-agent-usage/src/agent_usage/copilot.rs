use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::{
    collect_named_from_roots, env_path, extract_standard_tokens, first_counter, for_each_jsonl_value,
    has_ext, model_opt, record_flat_usage, record_sample, sample_time, string_field, FileDelta,
    UsageCounter,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut roots = vec![env_path("COPILOT_HOME").unwrap_or_else(|| home.join(".copilot")).join("session-state")];
    if let Some(app_data) = env_path("APPDATA") { roots.push(app_data.join("GitHub Copilot/session-state")); }
    collect_named_from_roots(roots, "events.jsonl")
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    if !has_ext(path, "jsonl") { return Ok(()); }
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
                        if item["tokenType"] == kind {
                            if let Some(c) = item["tokenCount"].as_u64() { sum = sum.saturating_add(c); found = true; }
                        }
                    }
                    found.then_some(sum)
                };
                let (raw_in, raw_out, raw_cr, raw_cw, _) = extract_standard_tokens(usage);
                let cache_read = detail("cache_read").unwrap_or(raw_cr);
                let cache_write = detail("cache_write").unwrap_or(raw_cw);
                let fresh_in = detail("input").unwrap_or_else(|| {
                    let cr = cache_read.min(raw_in);
                    raw_in.saturating_sub(cr).saturating_sub(cache_write.min(raw_in.saturating_sub(cr)))
                });
                let latency_ms = first_counter(usage, &["duration"]).filter(|&ms| ms > 0);
                let Some(counter) = UsageCounter::new(fresh_in, detail("output").unwrap_or(raw_out), cache_read, cache_write, 0)
                    .map(|c| c.with_estimated_latency_ms(latency_ms)) else { return };
                let Some(time) = sample_time(&event, path) else { return };
                let model = model_opt(string_field(usage, &["model", "modelName"])
                    .or_else(|| event.get("data").and_then(Value::as_object).and_then(|d| string_field(d, &["model", "modelName"]))));
                record_sample(delta, time, model, counter);
            }
            None => record_flat_usage(&event, path, delta, false, false, false),
            Some(_) => {}
        }
    })
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use crate::agent_usage::{add_counter, SPEED_ESTIMATE_MAX_DURATION_MS};
    use chrono::{Local, TimeZone};
    use serde_json::json;
    use std::fs;

    fn write_jsonl(name: &str, lines: &[Value]) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir()
            .join("ecpa-agent-usage-tests")
            .join(format!("copilot-speed-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("events.jsonl");
        let mut body = lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        body.push('\n');
        fs::write(&path, body).unwrap();
        (dir, path)
    }

    #[test]
    fn extracts_estimated_latency_from_duration_without_subtracting_ttft() {
        let ts = Local.with_ymd_and_hms(2026, 10, 10, 9, 8, 3).unwrap().to_rfc3339();
        let (dir, path) = write_jsonl(
            "basic",
            &[
                // Eligible: output=320 >= 200, duration=2988ms (must NOT subtract timeToFirstTokenMs)
                json!({
                    "type": "session.usage_record",
                    "id": "u1",
                    "timestamp": ts,
                    "data": {"usage": {
                        "model": "gpt-5-mini",
                        "inputTokens": 25301,
                        "outputTokens": 320,
                        "cacheReadTokens": 7680,
                        "cacheWriteTokens": 0,
                        "duration": 2988,
                        "timeToFirstTokenMs": 2906.8,
                        "copilotUsage": {"tokenDetails": [
                            {"tokenType": "input", "tokenCount": 17621},
                            {"tokenType": "cache_read", "tokenCount": 7680},
                            {"tokenType": "output", "tokenCount": 320}
                        ]}
                    }}
                }),
                // Too few output tokens (< 200): tokens counted, speed excluded
                json!({
                    "type": "session.usage_record",
                    "id": "u2",
                    "timestamp": ts,
                    "data": {"usage": {
                        "model": "gpt-5-mini",
                        "inputTokens": 1000,
                        "outputTokens": 85,
                        "duration": 2988,
                        "timeToFirstTokenMs": 1200.0
                    }}
                }),
                // Missing duration / over max duration: tokens counted, speed excluded
                json!({
                    "type": "session.usage_record",
                    "id": "u3",
                    "timestamp": ts,
                    "data": {"usage": {
                        "model": "gpt-5-mini",
                        "inputTokens": 1000,
                        "outputTokens": 400,
                        "duration": SPEED_ESTIMATE_MAX_DURATION_MS + 1
                    }}
                }),
                json!({
                    "type": "session.usage_record",
                    "id": "u4",
                    "timestamp": ts,
                    "data": {"usage": {
                        "model": "gpt-5-mini",
                        "inputTokens": 1000,
                        "outputTokens": 400
                    }}
                }),
            ],
        );

        let mut delta = FileDelta::default();
        read_file(&path, &mut delta).unwrap();
        let _ = fs::remove_dir_all(&dir);

        let mut total = UsageCounter::default();
        for c in delta.daily.values() {
            add_counter(&mut total, c);
        }
        assert_eq!(total.output_tokens, 320 + 85 + 400 + 400);
        assert_eq!(total.samples, 4);
        assert_eq!((total.speed_output_tokens, total.speed_generation_ms), (0, 0));
        assert_eq!((total.est_speed_output_tokens, total.est_speed_duration_ms), (320, 2988));
    }
}
