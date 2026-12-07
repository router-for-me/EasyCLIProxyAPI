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
    let api_ms = value
        .get("apiDurationMs")
        .and_then(|v| {
            v.as_u64().or_else(|| {
                v.as_f64()
                    .filter(|n| n.is_finite() && *n > 0.0 && *n <= u64::MAX as f64)
                    .map(|n| n.round() as u64)
            })
        })
        .filter(|&ms| ms > 0);
    UsageCounter::new(raw_in.saturating_sub(cached), get("outputTokens"), cached, 0, get("reasoningTokens"))
        .map(|c| c.with_cost(cost).with_estimated_latency_ms(api_ms))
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

#[cfg(test)]
mod speed_tests {
    use super::*;
    use crate::agent_usage::add_counter;
    use chrono::{Local, TimeZone};
    use serde_json::json;
    use std::fs;

    #[test]
    fn extracts_api_duration_ms_from_model_usage_and_top_level_usage() {
        let ts_secs = Local.with_ymd_and_hms(2026, 10, 29, 17, 0, 0).unwrap().timestamp();
        let dir = std::env::temp_dir()
            .join("ecpa-agent-usage-tests")
            .join(format!("grokbuild-speed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sess_dir = dir.join("sess-1");
        fs::create_dir_all(&sess_dir).unwrap();
        let path = sess_dir.join("updates.jsonl");

        let lines = [
            // Eligible per-model apiDurationMs
            json!({
                "timestamp": ts_secs,
                "method": "_x.ai/session/update",
                "params": {"update": {
                    "sessionUpdate": "turn_completed",
                    "prompt_id": "p-1",
                    "usage": {"modelUsage": {
                        "grok-4.5-build": {
                            "inputTokens": 16632,
                            "outputTokens": 420,
                            "cachedReadTokens": 1000,
                            "apiDurationMs": 5342,
                            "costUsdTicks": 338_880_000u64
                        }
                    }}
                }}
            }),
            // Eligible top-level usage fallback without modelUsage
            json!({
                "timestamp": ts_secs + 10,
                "method": "_x.ai/session/update",
                "params": {"update": {
                    "sessionUpdate": "turn_completed",
                    "prompt_id": "p-2",
                    "usage": {
                        "inputTokens": 2000,
                        "outputTokens": 250,
                        "cachedReadTokens": 0,
                        "apiDurationMs": 3200
                    }
                }}
            }),
            // Below output token guard (< 200) and zero apiDurationMs: excluded from speed
            json!({
                "timestamp": ts_secs + 20,
                "method": "_x.ai/session/update",
                "params": {"update": {
                    "sessionUpdate": "turn_completed",
                    "prompt_id": "p-3",
                    "usage": {"modelUsage": {
                        "grok-4.5-build": {
                            "inputTokens": 1000,
                            "outputTokens": 104,
                            "cachedReadTokens": 0,
                            "apiDurationMs": 5342
                        }
                    }}
                }}
            }),
            json!({
                "timestamp": ts_secs + 30,
                "method": "_x.ai/session/update",
                "params": {"update": {
                    "sessionUpdate": "turn_completed",
                    "prompt_id": "p-4",
                    "usage": {"modelUsage": {
                        "grok-4.5-build": {
                            "inputTokens": 1000,
                            "outputTokens": 300,
                            "cachedReadTokens": 0,
                            "apiDurationMs": 0
                        }
                    }}
                }}
            }),
        ];
        let mut body = lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        body.push('\n');
        fs::write(&path, body).unwrap();

        let mut delta = FileDelta::default();
        read_file(&path, &mut delta).unwrap();
        let _ = fs::remove_dir_all(&dir);

        let mut total = UsageCounter::default();
        for c in delta.daily.values() {
            add_counter(&mut total, c);
        }
        assert_eq!(total.output_tokens, 420 + 250 + 104 + 300);
        assert_eq!(total.samples, 4);
        assert_eq!((total.speed_output_tokens, total.speed_generation_ms), (0, 0));
        assert_eq!(
            (total.est_speed_output_tokens, total.est_speed_duration_ms),
            (420 + 250, 5342 + 3200)
        );
    }
}
