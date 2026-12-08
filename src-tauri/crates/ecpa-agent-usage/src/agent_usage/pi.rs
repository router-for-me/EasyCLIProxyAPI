use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use super::{
    collect_ext_from_roots, env_path, estimated_latency_ms, extract_standard_tokens, first_cost,
    for_each_jsonl_value, model_opt, parse_timestamp_value, record_sample, sample_time,
    string_field, FileDelta, SourceSyncContext, UsageCounter,
};

fn is_omp_title_header(path: &Path) -> bool {
    let Ok(file) = File::open(path) else { return false };
    let (mut reader, mut line) = (BufReader::new(file), String::new());
    for _ in 0..4 {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 { break; }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            return serde_json::from_str::<Value>(trimmed).ok().is_some_and(|v| v["type"] == "title");
        }
    }
    false
}

fn discover_with_shared(roots: BTreeSet<PathBuf>, want_omp: bool) -> Vec<PathBuf> {
    let mut files = collect_ext_from_roots(roots, "jsonl");
    if let Some(shared) = env_path("PI_CODING_AGENT_SESSION_DIR") {
        let mut seen: HashSet<PathBuf> = files.iter().cloned().collect();
        files.extend(collect_ext_from_roots([shared], "jsonl").into_iter().filter(|p| is_omp_title_header(p) == want_omp && seen.insert(p.clone())));
    }
    files
}

pub(super) fn discover_pi_files(home: &Path) -> Vec<PathBuf> {
    let mut roots = BTreeSet::from([home.join(".pi/agent/sessions"), home.join(".pi/sessions")]);
    if let Some(dir) = env_path("PI_CODING_AGENT_DIR") { roots.insert(dir.join("sessions")); }
    discover_with_shared(roots, false)
}

pub(super) fn discover_omp_files(home: &Path) -> Vec<PathBuf> {
    let omp_home = home.join(".omp");
    let mut roots = BTreeSet::from([omp_home.join("agent/sessions"), omp_home.join("sessions")]);
    if let Some(cfg) = env_path("PI_CONFIG_DIR") { roots.insert(cfg.join("agent/sessions")); }
    if let Ok(profile) = std::env::var("OMP_PROFILE").or_else(|_| std::env::var("PI_PROFILE")) {
        if !profile.trim().is_empty() { roots.insert(omp_home.join("profiles").join(profile.trim()).join("agent/sessions")); }
    }
    if let Ok(entries) = fs::read_dir(omp_home.join("profiles")) {
        roots.extend(entries.flatten().map(|e| e.path().join("agent/sessions")).filter(|p| p.is_dir()));
    }
    discover_with_shared(roots, true)
}

pub(super) fn build_pi_known_files(files: &[PathBuf]) -> HashSet<PathBuf> {
    let mut known = HashSet::with_capacity(files.len() * 2);
    for path in files {
        known.insert(path.clone());
        if let Ok(canon) = fs::canonicalize(path) { known.insert(canon); }
    }
    known
}

pub(super) fn counter_from_usage_map(usage: &Map<String, Value>) -> Option<UsageCounter> {
    let (input, output, cache_read, cache_write, reasoning) = extract_standard_tokens(usage);
    let cost = usage.get("cost").and_then(|v| v.as_object().and_then(|c| first_cost(c, &["total", "costUSD", "cost"])).or_else(|| v.as_f64()));
    UsageCounter::new(input, output, cache_read, cache_write, reasoning).map(|c| c.with_cost(cost))
}

fn is_known_session_file(raw: &str, parent_file: &Path, known: &HashSet<PathBuf>) -> bool {
    let candidate = PathBuf::from(raw.trim());
    let check = |p: &Path| known.contains(p) || fs::canonicalize(p).is_ok_and(|c| known.contains(&c));
    check(&candidate) || (candidate.is_relative() && parent_file.parent().is_some_and(|dir| check(&dir.join(&candidate))))
}

fn extract_latency_ms(carrier: &Map<String, Value>, entry_end_src: Option<&Map<String, Value>>) -> Option<u64> {
    if matches!(carrier.get("stopReason").and_then(Value::as_str), Some("error" | "aborted")) {
        return None;
    }
    if let Some(raw_duration) = carrier.get("duration").filter(|v| !v.is_null()) {
        return raw_duration
            .as_f64()
            .filter(|d| d.is_finite() && *d > 0.0)
            .and_then(|d| estimated_latency_ms(0, d.round() as i64));
    }
    let entry = entry_end_src?;
    let start = carrier.get("timestamp").and_then(parse_timestamp_value)?.timestamp_millis();
    let end = entry.get("timestamp").and_then(parse_timestamp_value)?.timestamp_millis();
    estimated_latency_ms(start, end)
}

fn record_usage_map(
    usage: &Map<String, Value>, model_src: &Map<String, Value>, fallback_model: Option<&Map<String, Value>>,
    time_src: &Value, fallback_time: Option<&Value>, latency_ms: Option<u64>, path: &Path, delta: &mut FileDelta,
) -> bool {
    let Some(counter) = counter_from_usage_map(usage).map(|c| c.with_estimated_latency_ms(latency_ms)) else { return false };
    let Some(time) = sample_time(time_src, path).or_else(|| fallback_time.and_then(|v| sample_time(v, path))) else { return false };
    let model = model_opt(
        string_field(model_src, &["responseModel", "model", "modelName"])
            .or_else(|| fallback_model.and_then(|m| string_field(m, &["model", "responseModel"]))),
    );
    record_sample(delta, time, model, counter);
    true
}

pub(super) fn read_pi_file(path: &Path, ctx: &SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    for_each_jsonl_value(path, &[b"usage", b"subagent"], |_, value| {
        let Some(obj) = value.as_object() else { return };
        match obj.get("type").and_then(Value::as_str) {
            Some("message") => {
                let Some(msg) = obj.get("message").and_then(Value::as_object) else { return };
                match msg.get("role").and_then(Value::as_str) {
                    Some("assistant") => if let Some(u) = msg.get("usage").and_then(Value::as_object) {
                        let latency = extract_latency_ms(msg, Some(obj));
                        record_usage_map(u, msg, None, &value, None, latency, path, delta);
                    },
                    Some("toolResult") if msg.get("toolName").and_then(Value::as_str) == Some("subagent") => {
                        for res in msg.get("details").and_then(|d| d.get("results")).and_then(Value::as_array).into_iter().flatten() {
                            let Some(res_obj) = res.as_object() else { continue };
                            if res_obj.get("sessionFile").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
                                .is_some_and(|sf| is_known_session_file(sf, path, &ctx.pi_known_files))
                            { continue; }
                            let mut extracted = false;
                            for child in res_obj.get("messages").and_then(Value::as_array).into_iter().flatten() {
                                if let Some(cm) = child.as_object().filter(|m| m.get("role").and_then(Value::as_str).is_none_or(|r| r == "assistant")) {
                                    if let Some(u) = cm.get("usage").and_then(Value::as_object) {
                                        // Parent toolResult entry timestamp is task completion, never per-request end time.
                                        let latency = extract_latency_ms(cm, None);
                                        extracted |= record_usage_map(u, cm, Some(res_obj), child, Some(&value), latency, path, delta);
                                    }
                                }
                            }
                            if !extracted {
                                if let Some(u) = res_obj.get("usage").and_then(Value::as_object) {
                                    record_usage_map(u, res_obj, None, &value, None, None, path, delta);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            None => if let Some(u) = obj.get("usage").and_then(Value::as_object) {
                let latency = extract_latency_ms(obj, None);
                record_usage_map(u, obj, None, &value, None, latency, path, delta);
            },
            Some(_) => {}
        }
    })
}

pub(super) fn read_omp_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    for_each_jsonl_value(path, &[b"usage"], |_, value| {
        let Some(obj) = value.as_object() else { return };
        let (src, latency) = match obj.get("type").and_then(Value::as_str) {
            Some("message") => match obj.get("message").and_then(Value::as_object) {
                Some(m) if m.get("role").and_then(Value::as_str) == Some("assistant") => (m, extract_latency_ms(m, Some(obj))),
                _ => return,
            },
            Some("model_usage") | None => (obj, extract_latency_ms(obj, None)),
            Some("compaction" | "branch_summary") => (obj, None),
            Some(_) => return,
        };
        if let Some(u) = src.get("usage").and_then(Value::as_object) {
            record_usage_map(u, src, None, &value, None, latency, path, delta);
        }
    })
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn extracts_omp_duration_and_pi_message_to_entry_delta() {
        let dir = std::env::temp_dir().join(format!("ecpa-pi-speed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let start = chrono::Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap();
        let start_ms = start.timestamp_millis();
        let end_rfc3339 = (start + chrono::Duration::milliseconds(4_500)).to_rfc3339();

        // 1. OMP: uses carrier.duration directly (rounded ms) and ignores aborted stopReason
        let omp_path = dir.join("omp.jsonl");
        let omp_lines = [
            json!({"type": "title", "v": 1, "title": "test"}),
            json!({
                "type": "message", "timestamp": end_rfc3339,
                "message": {
                    "role": "assistant", "model": "deepseek-v4.1-flash",
                    "duration": 6744.6, "stopReason": "toolUse",
                    "usage": {"input": 300, "output": 250, "cacheRead": 0, "cacheWrite": 0}
                }
            }),
            json!({
                "type": "message", "timestamp": end_rfc3339,
                "message": {
                    "role": "assistant", "model": "deepseek-v4.1-flash",
                    "duration": 5000.0, "stopReason": "aborted",
                    "usage": {"input": 100, "output": 220, "cacheRead": 0, "cacheWrite": 0}
                }
            }),
        ];
        fs::write(&omp_path, omp_lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();
        let mut omp_delta = FileDelta::default();
        read_omp_file(&omp_path, &mut omp_delta).unwrap();
        let oc = omp_delta.daily.get(&("2026-10-29".into(), "deepseek-v4.1-flash".into())).unwrap();
        assert_eq!(oc.output_tokens, 470);
        assert_eq!(oc.est_speed_output_tokens, 250);
        assert_eq!(oc.est_speed_duration_ms, 6745);
        assert_eq!((oc.speed_output_tokens, oc.speed_generation_ms), (0, 0));

        // 2. Pi: uses entry.timestamp - message.timestamp (4500ms); ignores parent timestamp for subagent child
        let pi_path = dir.join("pi.jsonl");
        let pi_lines = [
            json!({
                "type": "message", "timestamp": end_rfc3339,
                "message": {
                    "role": "assistant", "model": "claude-sonnet-4-5",
                    "timestamp": start_ms, "stopReason": "stop",
                    "usage": {"input": 400, "output": 300, "cacheRead": 0, "cacheWrite": 0}
                }
            }),
            json!({
                "type": "message", "timestamp": (start + chrono::Duration::seconds(30)).to_rfc3339(),
                "message": {
                    "role": "toolResult", "toolName": "subagent",
                    "details": {"results": [{
                        "messages": [{
                            "role": "assistant", "model": "claude-sonnet-4-5",
                            "timestamp": start_ms,
                            "usage": {"input": 200, "output": 250}
                        }]
                    }]}
                }
            }),
            // Explicit out-of-range native duration (50ms) must not fall back to entry.timestamp - message.timestamp
            json!({
                "type": "message", "timestamp": end_rfc3339,
                "message": {
                    "role": "assistant", "model": "claude-sonnet-4-5",
                    "timestamp": start_ms, "duration": 50, "stopReason": "stop",
                    "usage": {"input": 100, "output": 210, "cacheRead": 0, "cacheWrite": 0}
                }
            }),
        ];
        fs::write(&pi_path, pi_lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();
        let mut pi_delta = FileDelta::default();
        read_pi_file(&pi_path, &SourceSyncContext::default(), &mut pi_delta).unwrap();
        let pc = pi_delta.daily.get(&("2026-10-29".into(), "claude-sonnet-4-5".into())).unwrap();
        assert_eq!(pc.output_tokens, 760);
        assert_eq!(pc.est_speed_output_tokens, 300);
        assert_eq!(pc.est_speed_duration_ms, 4500);
        assert_eq!((pc.speed_output_tokens, pc.speed_generation_ms), (0, 0));
        let _ = fs::remove_dir_all(&dir);
    }
}
