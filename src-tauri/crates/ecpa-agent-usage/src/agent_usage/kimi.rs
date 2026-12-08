use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use super::{
    claim_dedup_id, collect_named_from_roots, env_path, estimated_latency_ms, first_counter,
    for_each_jsonl_value, local_from_epoch_ms, record_sample, sample_time, sanitize_opt, FileDelta,
    SourceSyncContext, UsageCounter, SPEED_ESTIMATE_MAX_DURATION_MS,
};

type UsageKey = (u64, u64, u64, u64);

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let share = env_path("KIMI_SHARE_DIR").unwrap_or_else(|| home.join(".kimi")).join("sessions");
    let code = env_path("KIMI_CODE_HOME").unwrap_or_else(|| home.join(".kimi-code")).join("sessions");
    collect_named_from_roots([share, code], "wire.jsonl")
}

fn agent_id_from_path(path: &Path) -> String {
    let mut comps = path.components().rev();
    match (comps.next(), comps.next(), comps.next()) {
        (_, Some(agent), Some(parent)) if parent.as_os_str().eq_ignore_ascii_case("agents") => agent.as_os_str().to_string_lossy().into_owned(),
        _ => "main".to_string(),
    }
}

fn timestamp_ms(value: &Value) -> Option<i64> {
    if let Some(t) = value.as_f64().filter(|t| t.is_finite() && *t > 0.0) {
        let ms = if t < 1e12 { t * 1000.0 } else { t };
        return (ms < i64::MAX as f64).then_some(ms as i64);
    }
    value.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|dt| dt.timestamp_millis())
}

fn valid_model(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|n| !n.is_empty() && !matches!(*n, "agent-loop" | "unknown"))
}

fn duration_ms(value: &Value) -> Option<i64> {
    value.as_f64()
        .filter(|v| v.is_finite() && (0.0..=SPEED_ESTIMATE_MAX_DURATION_MS as f64).contains(v))
        .map(|v| v.round() as i64)
}

#[derive(Default)]
struct RequestInfo { model: Option<String>, latency_ms: i64, request_ms: Option<i64> }

#[derive(Default)]
struct ActiveStep { uuid: String, turn_step: Option<String>, model: Option<String>, request_ms: Option<i64>, response_ms: Option<i64>, has_tools: bool }

#[derive(Default)]
struct RequestIndex { agent: String, step: Option<ActiveStep>, messages: HashMap<String, RequestInfo> }

impl RequestIndex {
    fn observe(&mut self, record: &Value) {
        if record["agentId"].as_str().is_some_and(|id| id != self.agent) { return; }
        match record["type"].as_str() {
            Some("agent.switched" | "agent.turn.started") => self.step = None,
            Some("llm.request") if record["kind"].as_str().is_none_or(|k| k == "loop") => {
                if let Some(step) = &mut self.step {
                    if step.turn_step.as_deref().zip(record["turnStep"].as_str()).is_some_and(|(a, b)| a != b) { return; }
                    step.model = valid_model(&record["model"]).map(str::to_owned);
                    step.request_ms = timestamp_ms(&record["time"]);
                    step.response_ms = None;
                    step.has_tools = false;
                }
            }
            Some("context.append_loop_event") => {
                let ev = &record["event"];
                match ev["type"].as_str() {
                    Some("step.begin") => self.step = ev["uuid"].as_str().map(|uuid| ActiveStep {
                        uuid: uuid.into(),
                        turn_step: ev["turnId"].as_str().zip(ev["step"].as_u64()).map(|(t, s)| format!("{t}.{s}")),
                        ..Default::default()
                    }),
                    Some("content.part" | "tool.call") => {
                        if let Some(step) = self.step.as_mut().filter(|s| ev["stepUuid"].as_str() == Some(s.uuid.as_str())) {
                            if ev["type"] == "tool.call" { step.has_tools = true; }
                            else { step.response_ms = step.response_ms.max(timestamp_ms(&record["time"])); }
                        }
                    }
                    Some("step.end") => {
                        if self.step.as_ref().is_some_and(|s| ev["uuid"].as_str() != Some(s.uuid.as_str())) { return; }
                        let step = self.step.take().unwrap_or_default();
                        let Some(id) = ev["messageId"].as_str().filter(|id| !id.is_empty()) else { return };
                        let has_native = ev.get("llmFirstTokenLatencyMs").is_some_and(|v| !v.is_null())
                            && ev.get("llmStreamDurationMs").is_some_and(|v| !v.is_null());
                        let native_lat = duration_ms(&ev["llmFirstTokenLatencyMs"])
                            .zip(duration_ms(&ev["llmStreamDurationMs"]))
                            .and_then(|(f, s)| f.checked_add(s))
                            .and_then(|total| estimated_latency_ms(0, total));
                        let end_ms = step.response_ms.or_else(|| (!step.has_tools).then(|| timestamp_ms(&record["time"])).flatten());
                        let est_lat = (!has_native)
                            .then(|| step.request_ms.zip(end_ms).and_then(|(s, e)| estimated_latency_ms(s, e)))
                            .flatten();
                        let info = self.messages.entry(id.into()).or_default();
                        info.model = step.model.or_else(|| info.model.take());
                        info.request_ms = step.request_ms.or(info.request_ms);
                        if let Some(lat) = native_lat.or(est_lat) { info.latency_ms = lat as i64; }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn get(&self, meta: &Value) -> Option<&RequestInfo> { self.messages.get(meta["messageId"].as_str()?) }
    fn model<'a>(&'a self, meta: &'a Value) -> Option<&'a str> {
        self.get(meta).and_then(|i| i.model.as_deref()).or_else(|| valid_model(&meta["model"]["model"])).or_else(|| valid_model(&meta["model"]))
    }
}

fn usage_key(usage: &Value) -> UsageKey {
    let get = |keys: &[&str]| usage.as_object().and_then(|m| first_counter(m, keys)).unwrap_or(0);
    (
        get(&["inputOther", "input_other", "input_tokens", "inputTokens"]),
        get(&["output", "output_tokens", "outputTokens"]),
        get(&["inputCacheRead", "input_cache_read", "cache_read_tokens"]),
        get(&["inputCacheCreation", "input_cache_creation", "cache_creation_tokens"]),
    )
}

pub(super) fn read_file(path: &Path, ctx: &mut SourceSyncContext, delta: &mut FileDelta) -> Result<(), ()> {
    let agent = agent_id_from_path(path);
    let is_main = agent == "main";
    let (mut requests, mut usage_models, mut pending) = (
        RequestIndex { agent: agent.clone(), ..Default::default() },
        HashMap::<UsageKey, VecDeque<Option<String>>>::new(),
        Vec::new(),
    );
    for_each_jsonl_value(
        path,
        &[b"usage", b"llm.request", b"step.begin", b"step.end", b"content.part", b"tool.call", b"agent.switched", b"agent.turn.started", b"token_usage"],
        |_, record| {
            if record["agentId"].as_str().is_some_and(|id| id != agent) { return; }
            match record["type"].as_str() {
                Some("agent.switched" | "agent.turn.started") => usage_models.clear(),
                Some("context.append_loop_event") if record["event"]["type"] == "step.begin" => usage_models.clear(),
                Some("usage.record") => {
                    usage_models.entry(usage_key(&record["usage"])).or_default().push_back(valid_model(&record["model"]).map(str::to_owned));
                    return;
                }
                _ => {}
            }
            requests.observe(&record);
            let (meta, usage_val) = match record["type"].as_str() {
                Some("agent.message.appended" | "human.agent.message.appended") if is_main => {
                    if record.pointer("/message/message/role").and_then(Value::as_str) != Some("assistant") { return; }
                    let meta = record["message"]["meta"].clone();
                    let Some(usage) = meta.get("usage").cloned() else { return };
                    (meta, usage)
                }
                Some("context.append_loop_event") if record["event"]["type"] == "step.end" => {
                    let ev = &record["event"];
                    let mut step_models = std::mem::take(&mut usage_models);
                    let Some(usage) = ev.get("usage").cloned() else { return };
                    let model = step_models.get_mut(&usage_key(&usage)).and_then(VecDeque::pop_front).flatten();
                    (serde_json::json!({"messageId": ev["messageId"], "model": {"provider": if is_main { "agent-loop" } else { "subagent" }, "model": model}}), usage)
                }
                None => {
                    let Some(usage) = record.get("usage").or_else(|| record.get("token_usage")).cloned() else { return };
                    (serde_json::json!({"messageId": record["messageId"], "model": {"provider": "legacy", "model": record["model"]}}), usage)
                }
                _ => return,
            };
            let counts = usage_key(&usage_val);
            if counts == (0, 0, 0, 0) { return; }
            let id = meta.get("messageId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
                .unwrap_or_else(|| format!("{:x}", Sha256::digest(record.to_string().as_bytes())));
            let provider = meta.pointer("/model/provider").and_then(Value::as_str).unwrap_or("unknown");
            pending.push((format!("kimi:{provider}:{id}"), meta, counts, timestamp_ms(&record["time"]), record));
        },
    )?;

    for (dedup_key, meta, (input, output, cache_read, cache_creation), committed_ms, fallback) in pending {
        if !claim_dedup_id(ctx, delta, dedup_key) { continue; }
        let info = requests.get(&meta);
        let model = requests.model(&meta).and_then(sanitize_opt);
        let time = match (info.and_then(|i| i.request_ms), committed_ms) {
            (Some(started), Some(committed)) => {
                let finished = started.saturating_add(info.map_or(0, |i| i.latency_ms).max(0));
                local_from_epoch_ms(if committed > 0 { finished.min(committed) } else { finished })
            }
            (Some(ms), None) | (None, Some(ms)) => local_from_epoch_ms(ms),
            (None, None) => sample_time(&fallback, path),
        };
        let latency_ms = info.and_then(|i| (i.latency_ms > 0).then_some(i.latency_ms as u64));
        if let (Some(time), Some(counter)) = (
            time,
            UsageCounter::new(input, output, cache_read, cache_creation, 0)
                .map(|c| c.with_estimated_latency_ms(latency_ms)),
        ) {
            record_sample(delta, time, model, counter);
        }
    }
    Ok(())
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn attaches_native_and_fallback_latency_to_usage_counter() {
        let dir = std::env::temp_dir().join(format!("ecpa-kimi-speed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let agent_dir = dir.join("ws/sess/agents/main");
        std::fs::create_dir_all(&agent_dir).unwrap();
        let wire = agent_dir.join("wire.jsonl");
        let base_ms = chrono::Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap().timestamp_millis();

        let lines = [
            // Request 1: native llmFirstTokenLatencyMs (600) + llmStreamDurationMs (2400) = 3000ms
            json!({"type": "context.append_loop_event", "time": base_ms, "event": {"type": "step.begin", "uuid": "s1", "turnId": "t1", "step": 1}}),
            json!({"type": "llm.request", "time": base_ms + 10, "kind": "loop", "turnStep": "t1.1", "model": "kimi-k2.5"}),
            json!({"type": "context.append_loop_event", "time": base_ms + 10_000, "event": {
                "type": "step.end", "uuid": "s1", "messageId": "m1",
                "llmFirstTokenLatencyMs": 600, "llmStreamDurationMs": 2400,
                "usage": {"inputOther": 500, "output": 300, "inputCacheRead": 0, "inputCacheCreation": 0}
            }}),
            // Request 2: fallback content.part end_ms - request_ms = 4000ms (excludes later tool.call & step.end)
            json!({"type": "context.append_loop_event", "time": base_ms + 20_000, "event": {"type": "step.begin", "uuid": "s2", "turnId": "t1", "step": 2}}),
            json!({"type": "llm.request", "time": base_ms + 20_100, "kind": "loop", "turnStep": "t1.2", "model": "kimi-k2.5"}),
            json!({"type": "context.append_loop_event", "time": base_ms + 24_100, "event": {"type": "content.part", "stepUuid": "s2"}}),
            json!({"type": "context.append_loop_event", "time": base_ms + 30_000, "event": {"type": "tool.call", "stepUuid": "s2"}}),
            json!({"type": "context.append_loop_event", "time": base_ms + 40_000, "event": {
                "type": "step.end", "uuid": "s2", "messageId": "m2",
                "usage": {"inputOther": 400, "output": 250, "inputCacheRead": 0, "inputCacheCreation": 0}
            }}),
            // Request 3: explicit out-of-range native duration (10 + 20 = 30ms < 100ms) must not fall back to wall-clock diff
            json!({"type": "context.append_loop_event", "time": base_ms + 50_000, "event": {"type": "step.begin", "uuid": "s3", "turnId": "t1", "step": 3}}),
            json!({"type": "llm.request", "time": base_ms + 50_100, "kind": "loop", "turnStep": "t1.3", "model": "kimi-k2.5"}),
            json!({"type": "context.append_loop_event", "time": base_ms + 54_100, "event": {
                "type": "step.end", "uuid": "s3", "messageId": "m3",
                "llmFirstTokenLatencyMs": 10, "llmStreamDurationMs": 20,
                "usage": {"inputOther": 200, "output": 210, "inputCacheRead": 0, "inputCacheCreation": 0}
            }}),
        ];
        std::fs::write(&wire, lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n").unwrap();

        let (mut ctx, mut delta) = (SourceSyncContext::default(), FileDelta::default());
        read_file(&wire, &mut ctx, &mut delta).unwrap();
        let c = delta.daily.get(&("2026-10-29".into(), "kimi-k2.5".into())).unwrap();
        assert_eq!(c.output_tokens, 760);
        assert_eq!(c.est_speed_output_tokens, 550);
        assert_eq!(c.est_speed_duration_ms, 7_000);
        assert_eq!((c.speed_output_tokens, c.speed_generation_ms), (0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
