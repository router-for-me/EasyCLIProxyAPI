use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use super::{
    collect_named_from_roots, env_path, first_counter, for_each_jsonl_value, local_from_epoch_ms,
    record_sample, sample_time, sanitize_model_name, FileDelta, SourceSyncContext, UsageCounter,
};

type UsageKey = (u64, u64, u64, u64);

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let share = env_path("KIMI_SHARE_DIR").unwrap_or_else(|| home.join(".kimi")).join("sessions");
    let code = env_path("KIMI_CODE_HOME").unwrap_or_else(|| home.join(".kimi-code")).join("sessions");
    collect_named_from_roots([share, code], "wire.jsonl")
}

fn agent_id_from_path(path: &Path) -> String {
    let mut comps = path.components().rev();
    let (_, Some(agent), Some(parent)) = (comps.next(), comps.next(), comps.next()) else {
        return "main".to_string();
    };
    if parent.as_os_str().eq_ignore_ascii_case("agents") {
        agent.as_os_str().to_string_lossy().into_owned()
    } else {
        "main".to_string()
    }
}

fn timestamp_ms(value: &Value) -> Option<i64> {
    if let Some(t) = value.as_f64().filter(|t| t.is_finite() && *t > 0.0) {
        let ms = if t < 1e12 { t * 1000.0 } else { t };
        return (ms < i64::MAX as f64).then_some(ms as i64);
    }
    value.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|dt| dt.timestamp_millis())
}

fn valid_model_name(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|n| !n.is_empty() && !matches!(*n, "agent-loop" | "unknown"))
}

fn duration_ms(value: &Value) -> Option<i64> {
    value.as_f64().filter(|v| v.is_finite() && (0.0..=3_600_000.0).contains(v)).map(|v| v.round() as i64)
}

#[derive(Debug, Default)]
struct RequestInfo {
    model: Option<String>,
    latency_ms: i64,
    request_ms: Option<i64>,
}

#[derive(Default)]
struct ActiveStep {
    uuid: String,
    turn_step: Option<String>,
    model: Option<String>,
    request_ms: Option<i64>,
    response_ms: Option<i64>,
    has_tools: bool,
}

#[derive(Default)]
struct RequestIndex {
    agent: String,
    step: Option<ActiveStep>,
    messages: HashMap<String, RequestInfo>,
}

impl RequestIndex {
    fn observe(&mut self, record: &Value) {
        if record["agentId"].as_str().is_some_and(|id| id != self.agent) {
            return;
        }
        match record["type"].as_str() {
            Some("agent.switched" | "agent.turn.started") => self.step = None,
            Some("llm.request") if record["kind"].as_str().is_none_or(|k| k == "loop") => {
                if let Some(step) = &mut self.step {
                    if step.turn_step.as_deref().zip(record["turnStep"].as_str()).is_some_and(|(a, b)| a != b) {
                        return;
                    }
                    step.model = valid_model_name(&record["model"]).map(str::to_owned);
                    step.request_ms = timestamp_ms(&record["time"]);
                    step.response_ms = None;
                    step.has_tools = false;
                }
            }
            Some("context.append_loop_event") => {
                let event = &record["event"];
                match event["type"].as_str() {
                    Some("step.begin") => {
                        self.step = event["uuid"].as_str().map(|uuid| ActiveStep {
                            uuid: uuid.into(),
                            turn_step: event["turnId"].as_str().zip(event["step"].as_u64()).map(|(t, s)| format!("{t}.{s}")),
                            ..Default::default()
                        });
                    }
                    Some("content.part" | "tool.call") => {
                        if let Some(step) = self.step.as_mut().filter(|s| event["stepUuid"].as_str() == Some(s.uuid.as_str())) {
                            if event["type"] == "tool.call" { step.has_tools = true; }
                            else { step.response_ms = step.response_ms.max(timestamp_ms(&record["time"])); }
                        }
                    }
                    Some("step.end") => {
                        if self.step.as_ref().is_some_and(|s| event["uuid"].as_str() != Some(s.uuid.as_str())) {
                            return;
                        }
                        let step = self.step.take().unwrap_or_default();
                        let Some(id) = event["messageId"].as_str().filter(|id| !id.is_empty()) else { return };
                        let native_lat = duration_ms(&event["llmFirstTokenLatencyMs"])
                            .zip(duration_ms(&event["llmStreamDurationMs"]))
                            .map(|(f, s)| f.saturating_add(s))
                            .filter(|ms| *ms > 0);
                        let end_ms = step.response_ms.or_else(|| (!step.has_tools).then(|| timestamp_ms(&record["time"])).flatten());
                        let est_lat = step.request_ms.zip(end_ms).and_then(|(s, e)| (e > s && e - s <= 3_600_000).then_some(e - s));
                        let latency_ms = native_lat.or(est_lat).unwrap_or(0);
                        let info = self.messages.entry(id.into()).or_default();
                        info.model = step.model.or_else(|| info.model.take());
                        info.request_ms = step.request_ms.or(info.request_ms);
                        if latency_ms > 0 { info.latency_ms = latency_ms; }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn get(&self, meta: &Value) -> Option<&RequestInfo> {
        self.messages.get(meta["messageId"].as_str()?)
    }
    fn model<'a>(&'a self, meta: &'a Value) -> Option<&'a str> {
        self.get(meta)
            .and_then(|i| i.model.as_deref())
            .or_else(|| valid_model_name(&meta["model"]["model"]))
            .or_else(|| valid_model_name(&meta["model"]))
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
    let mut requests = RequestIndex { agent: agent.clone(), ..Default::default() };
    let mut usage_models: HashMap<UsageKey, VecDeque<Option<String>>> = HashMap::new();
    let mut pending: Vec<(String, Value, UsageKey, Option<i64>, Value)> = Vec::new();

    for_each_jsonl_value(
        path,
        &[b"usage", b"llm.request", b"step.begin", b"step.end", b"content.part", b"tool.call", b"agent.switched", b"agent.turn.started", b"token_usage"],
        |_, record| {
            if record["agentId"].as_str().is_some_and(|id| id != agent) {
                return;
            }
            match record["type"].as_str() {
                Some("agent.switched" | "agent.turn.started") => usage_models.clear(),
                Some("context.append_loop_event") if record["event"]["type"] == "step.begin" => usage_models.clear(),
                _ => {}
            }
            if record["type"].as_str() == Some("usage.record") {
                usage_models.entry(usage_key(&record["usage"])).or_default()
                    .push_back(valid_model_name(&record["model"]).map(str::to_owned));
                return;
            }
            requests.observe(&record);

            let (meta, usage_val) = match record["type"].as_str() {
                Some("agent.message.appended" | "human.agent.message.appended") if is_main => {
                    if record.pointer("/message/message/role").and_then(Value::as_str) != Some("assistant") {
                        return;
                    }
                    let meta = record["message"]["meta"].clone();
                    let Some(usage) = meta.get("usage").cloned() else { return };
                    (meta, usage)
                }
                Some("context.append_loop_event") => {
                    let event = &record["event"];
                    if event["type"].as_str() != Some("step.end") {
                        return;
                    }
                    let mut step_models = std::mem::take(&mut usage_models);
                    let Some(usage) = event.get("usage").cloned() else { return };
                    let model = step_models.get_mut(&usage_key(&usage)).and_then(VecDeque::pop_front).flatten();
                    let provider = if is_main { "agent-loop" } else { "subagent" };
                    (serde_json::json!({"messageId": event["messageId"], "model": {"provider": provider, "model": model}}), usage)
                }
                None => {
                    let Some(usage) = record.get("usage").or_else(|| record.get("token_usage")).cloned() else { return };
                    (serde_json::json!({"messageId": record["messageId"], "model": {"provider": "legacy", "model": record["model"]}}), usage)
                }
                _ => return,
            };
            let counts = usage_key(&usage_val);
            if counts == (0, 0, 0, 0) {
                return;
            }
            let identity = meta.get("messageId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
                .unwrap_or_else(|| format!("{:x}", Sha256::digest(record.to_string().as_bytes())));
            let provider = meta.pointer("/model/provider").and_then(Value::as_str).unwrap_or("unknown");
            pending.push((format!("kimi:{provider}:{identity}"), meta, counts, timestamp_ms(&record["time"]), record));
        },
    )?;

    let mut file_seen = HashSet::new();
    for (dedup_key, meta, (input, output, cache_read, cache_creation), committed_ms, fallback) in pending {
        if !file_seen.insert(dedup_key.clone()) || !ctx.seen_ids.insert(dedup_key.clone()) {
            continue;
        }
        delta.claimed_ids.push(dedup_key);
        let info = requests.get(&meta);
        let model = requests.model(&meta).map(sanitize_model_name).filter(|m| !m.is_empty());
        let time = match (info.and_then(|i| i.request_ms), committed_ms) {
            (Some(started), Some(committed)) => {
                let finished = started.saturating_add(info.map_or(0, |i| i.latency_ms).max(0));
                local_from_epoch_ms(if committed > 0 { finished.min(committed) } else { finished })
            }
            (Some(ms), None) | (None, Some(ms)) => local_from_epoch_ms(ms),
            (None, None) => sample_time(&fallback, path),
        };
        if let (Some(time), Some(counter)) = (time, UsageCounter::new(input, output, cache_read, cache_creation, 0)) {
            record_sample(delta, time, model, counter);
        }
    }
    Ok(())
}
