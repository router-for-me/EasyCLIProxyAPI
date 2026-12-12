//! OpenAI-compatible / CPA API model discovery, chat & tool-calling probe,
//! catalogue injection preview, and Cloud Proxy diagnostics reader.

use crate::StrErr;
use futures_util::StreamExt;
use regex::Regex;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

pub(crate) const DEFAULT_CONTEXT_TOKENS: u32 = 512_000;
pub(crate) const DEFAULT_ORCHESTRATOR_CONTEXT_TOKENS: u32 = 353_000;
const MIN_CONTEXT_TOKENS: u32 = 8_000;
const MAX_CONTEXT_TOKENS: u32 = 10_000_000;
const VALID_REASONING_EFFORTS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];
const DEFAULT_REASONING_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

static DATE_SUFFIX_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-\d{4}-\d{2}-\d{2}$").expect("valid regex"));
static GPT_LARGE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^gpt-([5-9]|\d{2,})").expect("valid regex"));
static VENDOR_EFFORTS: LazyLock<Vec<(Regex, &'static [&'static str])>> = LazyLock::new(|| {
    vec![
        (Regex::new(r"^glm-5\.[34]").expect("valid regex"), &["low", "high", "max"]),
        (Regex::new(r"^glm-5\.2").expect("valid regex"), &["none", "high", "max"]),
        (Regex::new(r"^deepseek-(flash|v4)").expect("valid regex"), &["none", "low", "high", "max"]),
        (Regex::new(r"^kimi-k3").expect("valid regex"), &["low", "high", "max"]),
        (Regex::new(r"^qwen4-max").expect("valid regex"), &["none", "low", "high", "xhigh"]),
        (Regex::new(r"^qwen3\.8-").expect("valid regex"), &["none", "low", "medium", "xhigh"]),
        (Regex::new(r"^doubao-seed-(2-1|evolving)").expect("valid regex"), &["minimal", "low", "medium", "high"]),
        (Regex::new(r"^minimax-m3\.1-flash").expect("valid regex"), &["low", "medium", "high", "xhigh", "max"]),
        (Regex::new(r"^grok-4\.[67]").expect("valid regex"), &["low", "medium", "high", "xhigh"]),
        (Regex::new(r"^grok-4\.5").expect("valid regex"), &["low", "medium", "high"]),
        (Regex::new(r"^gemini-4-(neon|hydrogen)").expect("valid regex"), &["low", "medium", "high", "xhigh"]),
        (Regex::new(r"^gemini-4-(carbon|argon)").expect("valid regex"), &["low", "medium", "high"]),
        (Regex::new(r"^gemini-3(\.\d+)?-flash").expect("valid regex"), &["minimal", "low", "medium", "high"]),
        (Regex::new(r"^gemini-2\.5-flash").expect("valid regex"), &["none", "low", "medium", "high"]),
        (Regex::new(r"^gemini-2\.5-pro").expect("valid regex"), &["low", "medium", "high"]),
    ]
});

pub(crate) fn default_reasoning_efforts() -> Vec<String> {
    DEFAULT_REASONING_EFFORTS.iter().map(|s| (*s).to_string()).collect()
}

pub(crate) fn orchestrator_context_tokens_for(context_tokens: u32, custom: Option<u32>) -> u32 {
    let clamped_ctx = context_tokens.clamp(MIN_CONTEXT_TOKENS, MAX_CONTEXT_TOKENS);
    match custom {
        Some(v) => v.clamp(MIN_CONTEXT_TOKENS, MAX_CONTEXT_TOKENS),
        None => clamped_ctx.min(DEFAULT_ORCHESTRATOR_CONTEXT_TOKENS),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscoveredModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning_efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelTestResult {
    pub ok: bool,
    pub mode: String,
    pub wire_used: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_preview: Option<String>,
    pub latency_ms: u64,
}
impl ModelTestResult {
    fn new(ok: bool, mode: &str, wire_used: &str, message: impl Into<String>, response_preview: Option<String>, latency_ms: u64) -> Self {
        Self { ok, mode: mode.into(), wire_used: wire_used.into(), message: message.into(), response_preview, latency_ms }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CataloguePreviewEntry {
    pub id: String,
    pub group_id: String,
    pub connection_id: String,
    pub display_name: String,
    pub placeholder_model: String,
    pub model: String,
    pub source: String,
    pub effort: Option<String>,
    pub context_tokens: u32,
    pub orchestrator_context_tokens: u32,
    pub orchestrator_only: bool,
    pub max_tokens: u32,
    pub max_output_tokens: u32,
    pub supports_images: bool,
    pub supports_thinking: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct ExternalCallRecord {
    pub at: Option<String>,
    pub model: Option<String>,
    pub provider_model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub session: Option<String>,
    pub request_type: Option<String>,
    pub user_turns: Option<u64>,
    pub system_update: Option<bool>,
    pub generations: Option<u64>,
    pub post_attempts: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub failed: Option<bool>,
    pub cancelled: Option<bool>,
    pub unoffered_calls: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticsSnapshot {
    pub inventory_path: String,
    pub calls_path: String,
    pub updated_at: Option<String>,
    pub total_requests: u64,
    pub external_requests: u64,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub cache_hit_rate: f64,
    pub recent_calls: Vec<ExternalCallRecord>,
    pub catalogue_preview: Vec<CataloguePreviewEntry>,
}

fn is_private_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 169 && b == 254)
}

fn is_private_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_private_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    ip.is_loopback()
        || (seg0 & 0xfe00) == 0xfc00 // fc00::/7 ULA
        || (seg0 & 0xffc0) == 0xfe80 // fe80::/10 link-local
}

fn is_local_or_private_host(host: &str) -> bool {
    let bare = host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    if bare.is_empty() {
        return false;
    }
    if bare == "localhost" || bare.ends_with(".localhost") || bare.ends_with(".local")
        || bare.ends_with(".internal") || bare.ends_with(".home.arpa")
    {
        return true;
    }
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => is_private_ipv4(v4),
            IpAddr::V6(v6) => is_private_ipv6(v6),
        };
    }
    // Single-label hostnames (e.g. Docker/LAN service names like `ollama`, `litellm`)
    !bare.contains('.')
}

pub(crate) fn normalize_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let url = reqwest::Url::parse(trimmed).map_err(|_| format!("Invalid model endpoint URL: {trimmed:?}"))?;
    let host = url.host_str().unwrap_or("");
    if url.scheme() != "https" && !(url.scheme() == "http" && is_local_or_private_host(host)) {
        return Err("The model endpoint must use HTTPS or local/LAN HTTP".into());
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err("The model endpoint must not contain credentials, a query, or a fragment".into());
    }
    Ok(url.as_str().trim_end_matches('/').into())
}

pub(crate) fn normalize_reasoning_efforts(values: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    values.iter().map(|s| s.trim().to_ascii_lowercase())
        .filter(|l| VALID_REASONING_EFFORTS.contains(&l.as_str()) && seen.insert(l.clone()))
        .collect()
}

pub(crate) fn validate_context_tokens(value: u32) -> Result<u32, String> {
    if !(MIN_CONTEXT_TOKENS..=MAX_CONTEXT_TOKENS).contains(&value) {
        return Err(format!("Context window size must be between {}K and {}K", MIN_CONTEXT_TOKENS / 1000, MAX_CONTEXT_TOKENS / 1000));
    }
    Ok(value)
}

pub(crate) fn known_reasoning_efforts(model: &str) -> Vec<String> {
    let lower = model.trim().to_ascii_lowercase();
    let base_name = lower.rsplit('/').next().unwrap_or(&lower);
    let stripped = DATE_SUFFIX_RE.replace(base_name, "");
    let list: &[&str] = match stripped.as_ref() {
        "gpt-6.2-astra" | "gpt-6.2-sol" | "gpt-6.1-sol" | "gpt-6-astra" => &["low", "medium", "high", "xhigh", "max"],
        "gpt-6.1-terra" | "gpt-6-sol" | "gpt-6-luna" | "gpt-5.6" | "gpt-5.6-sol"
        | "gpt-5.6-terra" | "gpt-5.6-luna" => &["none", "low", "medium", "high", "xhigh", "max"],
        "gpt-5.5" | "gpt-5.4" | "gpt-5.2" => &["none", "low", "medium", "high", "xhigh"],
        "gpt-5" | "gpt-5-mini" | "gpt-5-nano" => &["minimal", "low", "medium", "high"],
        "o3" | "o3-mini" | "o4-mini" => &["low", "medium", "high"],
        _ => VENDOR_EFFORTS
            .iter()
            .find_map(|(re, efforts)| re.is_match(base_name).then_some(*efforts))
            .unwrap_or(&[]),
    };
    list.iter().map(|s| (*s).to_string()).collect()
}

fn uses_responses_api(base_url: &str, model: &str, wire_mode: &str, has_tools: bool) -> bool {
    match wire_mode {
        "responses" => true,
        "chat_completions" => false,
        _ => has_tools
            && reqwest::Url::parse(base_url).ok().is_some_and(|u| u.scheme() == "https" && u.host_str() == Some("api.openai.com"))
            && !known_reasoning_efforts(model).is_empty(),
    }
}

pub(crate) fn build_catalogue_preview(connections: &[super::ResolvedConnection]) -> Vec<CataloguePreviewEntry> {
    let (mut entries, mut slot) = (Vec::new(), 1200u32);
    for conn in connections.iter().filter(|c| c.enabled) {
        let group = format!("ecpa-ext-{}", conn.id.chars().filter(|&c| c != '-').take(12).collect::<String>());
        let host = if conn.source == "cpa" { "CPA".into() } else {
            reqwest::Url::parse(&conn.base_url).ok().and_then(|u| {
                let h = u.host_str()?.to_string();
                Some(u.port().map_or(h.clone(), |p| format!("{h}:{p}")))
            }).unwrap_or_else(|| conn.base_url.clone())
        };
        let head = conn.display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&conn.model);
        let base_label = format!("{head} · {host}");
        let efforts = if let Some(override_efforts) = &conn.reasoning_efforts_override {
            override_efforts.clone()
        } else if !conn.reasoning_efforts.is_empty() {
            conn.reasoning_efforts.clone()
        } else {
            known_reasoning_efforts(&conn.model)
        };
        let context_tokens = conn.context_tokens.clamp(MIN_CONTEXT_TOKENS, MAX_CONTEXT_TOKENS);
        let orchestrator_context_tokens = orchestrator_context_tokens_for(context_tokens, conn.orchestrator_context_tokens);
        let max_output_tokens = (if GPT_LARGE_RE.is_match(&conn.model) { 128_000 } else { 32_768 }).min(context_tokens / 2);
        let max_tokens = context_tokens.saturating_add(max_output_tokens.max(40_000));
        let opts: Vec<Option<String>> = if efforts.is_empty() { vec![None] } else { efforts.into_iter().map(Some).collect() };
        for effort in opts {
            let (id, display_name, supports_thinking) = match &effort {
                Some(e) => {
                    let mut ch = e.chars();
                    let cap = ch.next().map_or_else(String::new, |c| c.to_uppercase().collect::<String>() + ch.as_str());
                    (format!("{group}-{e}"), format!("{base_label} ({cap})"), true)
                }
                None => (group.clone(), base_label.clone(), false),
            };
            entries.push(CataloguePreviewEntry {
                id,
                group_id: group.clone(),
                connection_id: conn.id.clone(),
                display_name,
                placeholder_model: format!("MODEL_PLACEHOLDER_M{slot}"),
                model: conn.model.clone(),
                source: conn.source.clone(),
                effort,
                context_tokens,
                orchestrator_context_tokens,
                orchestrator_only: conn.orchestrator_only,
                max_tokens,
                max_output_tokens,
                supports_images: conn.supports_images,
                supports_thinking,
            });
            slot += 1;
        }
    }
    entries
}

async fn send_api_request(
    url: &str, api_key: Option<&str>, accept: &str, timeout_secs: u64, json_body: Option<&Value>, err_prefix: &str,
) -> Result<reqwest::Response, String> {
    let client = ecpa_core::shared_http_client("", false, false)?;
    let mut req = match json_body {
        Some(body) => client.post(url).header(CONTENT_TYPE, "application/json").json(body),
        None => client.get(url),
    }
    .timeout(Duration::from_secs(timeout_secs))
    .header(USER_AGENT, "ecpa-antigravity")
    .header(ACCEPT, accept);
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {key}"));
    }
    let resp = req.send().await.ctx(&format!("Request to {url} failed"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<Value>(&body).ok()
            .and_then(|v| v.get("error").and_then(|e| e.get("message")).or_else(|| v.get("message")).and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        return Err(if detail.is_empty() { format!("{err_prefix}: HTTP {}", status.as_u16()) }
            else { format!("{err_prefix}: HTTP {} ({})", status.as_u16(), detail.chars().take(400).collect::<String>()) });
    }
    Ok(resp)
}

pub(crate) async fn discover_models(base_url: &str, api_key: Option<&str>) -> Result<Vec<DiscoveredModel>, String> {
    let url = format!("{}/models", normalize_base_url(base_url)?);
    let json: Value = send_api_request(&url, api_key, "application/json", 30, None, "Failed to fetch models")
        .await?.json().await.ctx("Invalid model list JSON")?;
    let data = json.get("data").and_then(Value::as_array)
        .ok_or_else(|| "Provider returned an unsupported /models response format".to_string())?;
    let mut map = BTreeMap::new();
    for item in data {
        let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue; };
        if map.contains_key(id) { continue; }
        let efforts_raw: Vec<String> = item.get("supported_reasoning_efforts").or_else(|| item.get("reasoning_efforts"))
            .and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let context_tokens = ["context_window", "context_length", "max_context_length"].into_iter()
            .find_map(|k| item.get(k).and_then(Value::as_u64))
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| (MIN_CONTEXT_TOKENS..=MAX_CONTEXT_TOKENS).contains(&n));
        map.insert(id.to_string(), DiscoveredModel { id: id.into(), reasoning_efforts: normalize_reasoning_efforts(&efforts_raw), context_tokens });
    }
    Ok(map.into_values().collect())
}

fn find_sse_boundary(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    for i in 0..b.len().saturating_sub(1) {
        match (b[i], b[i + 1]) {
            (b'\r', b'\n') if b.get(i + 2..i + 4) == Some(b"\r\n") => return Some((i, 4)),
            (b'\r', b'\n') if b.get(i + 2) == Some(&b'\n') => return Some((i, 3)),
            (b'\n', b'\n') => return Some((i, 2)),
            (b'\n', b'\r') if b.get(i + 2) == Some(&b'\n') => return Some((i, 3)),
            _ => {}
        }
    }
    None
}

fn extract_sse_data(frame: &str) -> Option<String> {
    let lines: Vec<&str> = frame.lines().filter_map(|l| l.strip_prefix("data:")).map(|l| l.strip_prefix(' ').unwrap_or(l)).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

async fn read_sse_events(resp: reqwest::Response) -> Result<Vec<String>, String> {
    let (mut stream, mut buf, mut events) = (resp.bytes_stream(), String::new(), Vec::new());
    while let Some(chunk) = stream.next().await {
        buf.push_str(&String::from_utf8_lossy(&chunk.ctx("Stream read error")?));
        while let Some((idx, sep)) = find_sse_boundary(&buf) {
            let raw = buf[..idx].to_string();
            buf.drain(..idx + sep);
            if let Some(joined) = extract_sse_data(&raw) {
                if joined == "[DONE]" { return Ok(events); }
                events.push(joined);
            }
        }
    }
    if let Some(joined) = extract_sse_data(&buf).filter(|s| s != "[DONE]") { events.push(joined); }
    Ok(events)
}

#[derive(Default)]
struct ParsedToolCall { id: String, name: String, arguments: String }
struct StreamOutcome { text: String, tool_calls: Vec<ParsedToolCall>, finish_reason: Option<String> }

fn parse_sse_outcome(events: &[String], use_responses: bool) -> Result<StreamOutcome, String> {
    fn vstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k).and_then(Value::as_str) }
    let (mut text, mut finish_reason, mut calls_map, mut tool_calls) = (String::new(), None, BTreeMap::<usize, ParsedToolCall>::new(), Vec::new());
    for data in events {
        let ev: Value = serde_json::from_str(data).map_err(|_| "Model provider returned invalid JSON in SSE stream".to_string())?;
        if !use_responses {
            if let Some(err) = ev.get("error") {
                return Err(format!("Model provider reported a stream error: {}", vstr(err, "message").unwrap_or("Stream error")));
            }
            let Some(choice) = ev.get("choices").and_then(Value::as_array)
                .and_then(|a| a.iter().find(|c| matches!(c.get("index").and_then(Value::as_u64), None | Some(0)))) else { continue; };
            if let Some(delta) = choice.get("delta") {
                for k in ["content", "refusal"] { if let Some(s) = vstr(delta, k) { text.push_str(s); } }
                for tc in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    let e = calls_map.entry(tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize).or_default();
                    if let Some(id) = vstr(tc, "id") { e.id.push_str(id); }
                    if let Some(f) = tc.get("function") {
                        if let Some(n) = vstr(f, "name") { e.name.push_str(n); }
                        if let Some(a) = vstr(f, "arguments") { e.arguments.push_str(a); }
                    }
                }
            }
            if let Some(fr) = vstr(choice, "finish_reason") { finish_reason = Some(fr.into()); }
        } else {
            match vstr(&ev, "type") {
                Some("response.output_text.delta" | "response.refusal.delta") => if let Some(d) = vstr(&ev, "delta") { text.push_str(d); },
                Some("response.completed" | "response.incomplete") => if let Some(resp) = ev.get("response") {
                    finish_reason = vstr(resp, "status").map(str::to_string);
                    for item in resp.get("output").and_then(Value::as_array).into_iter().flatten() {
                        if vstr(item, "type") == Some("function_call") {
                            tool_calls.push(ParsedToolCall {
                                id: vstr(item, "call_id").unwrap_or("").into(),
                                name: vstr(item, "name").unwrap_or("").into(),
                                arguments: vstr(item, "arguments").unwrap_or("{}").into(),
                            });
                        } else if text.is_empty() && vstr(item, "type") == Some("message") {
                            for part in item.get("content").and_then(Value::as_array).into_iter().flatten() {
                                if let Some(t) = vstr(part, "text").or_else(|| vstr(part, "refusal")) {
                                    text.push_str(t);
                                }
                            }
                        }
                    }
                },
                Some("response.failed" | "error") => {
                    let msg = ev.get("error").or_else(|| ev.get("response").and_then(|r| r.get("error")))
                        .and_then(|e| vstr(e, "message")).unwrap_or("Responses API stream error");
                    return Err(format!("Model provider reported a response error: {msg}"));
                }
                _ => {}
            }
        }
    }
    if !use_responses { tool_calls = calls_map.into_values().collect(); }
    Ok(StreamOutcome { text, tool_calls, finish_reason })
}

async fn send_wire_probe(base: &str, api_key: &str, use_resp: bool, payload: &Value) -> Result<StreamOutcome, String> {
    let url = format!("{base}/{}", if use_resp { "responses" } else { "chat/completions" });
    let resp = send_api_request(&url, Some(api_key), "text/event-stream", 60, Some(payload), "Model provider returned").await?;
    parse_sse_outcome(&read_sse_events(resp).await?, use_resp)
}

fn wire_payload(use_resp: bool, model: &str, items: Value, tools: Option<(Value, &str, bool)>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("model".into(), json!(model));
    obj.insert((if use_resp { "input" } else { "messages" }).into(), items);
    obj.insert("stream".into(), json!(true));
    if use_resp { obj.insert("store".into(), json!(false)); }
    if let Some((schema, choice, disable_parallel)) = tools {
        obj.insert("tools".into(), schema);
        obj.insert("tool_choice".into(), json!(choice));
        if use_resp && disable_parallel { obj.insert("parallel_tool_calls".into(), json!(false)); }
    }
    Value::Object(obj)
}

fn tool_schema(use_resp: bool) -> Value {
    let (params, desc) = (json!({ "type": "object", "properties": {} }), "Read the short text generated for this connection test.");
    if use_resp { json!([{ "type": "function", "name": "read_sample", "description": desc, "parameters": params, "strict": false }]) }
    else { json!([{ "type": "function", "function": { "name": "read_sample", "description": desc, "parameters": params } }]) }
}

pub(crate) async fn test_connection_chat(base_url: &str, api_key: &str, model: &str, wire_mode: &str) -> Result<ModelTestResult, String> {
    let base = normalize_base_url(base_url)?;
    let use_resp = uses_responses_api(&base, model, wire_mode, false);
    let wire = if use_resp { "responses" } else { "chat_completions" };
    let started = Instant::now();
    let payload = wire_payload(use_resp, model, json!([{ "role": "user", "content": "Reply with OK." }]), None);
    let outcome = send_wire_probe(&base, api_key, use_resp, &payload).await?;
    let ms = started.elapsed().as_millis() as u64;
    if outcome.finish_reason.is_none() {
        return Ok(ModelTestResult::new(false, "chat", wire, "Model stream ended before a finish event.", None, ms));
    }
    let trimmed = outcome.text.trim();
    if trimmed.is_empty() {
        return Ok(ModelTestResult::new(false, "chat", wire, "Provider returned no text content.", None, ms));
    }
    let preview: String = trimmed.chars().take(200).collect();
    Ok(ModelTestResult::new(true, "chat", wire, preview.clone(), Some(preview), ms))
}

pub(crate) async fn test_connection_tools(base_url: &str, api_key: &str, model: &str, wire_mode: &str) -> Result<ModelTestResult, String> {
    let base = normalize_base_url(base_url)?;
    let use_resp = uses_responses_api(&base, model, wire_mode, true);
    let wire = if use_resp { "responses" } else { "chat_completions" };
    let started = Instant::now();
    let mut rand_bytes = [0u8; 8];
    getrandom::fill(&mut rand_bytes).ctx("Failed to generate probe token")?;
    let sample = format!("ecpa-probe-{}", rand_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let prompt = "Call read_sample, then reply with the exact text returned by the tool.";
    let (first_choice, second_choice) = if model.starts_with("acp/") { ("auto", "auto") } else { ("required", "none") };
    let tools = tool_schema(use_resp);

    let turn1 = wire_payload(use_resp, model, json!([{ "role": "user", "content": prompt }]), Some((tools.clone(), first_choice, true)));
    let first = send_wire_probe(&base, api_key, use_resp, &turn1).await?;
    if first.tool_calls.len() != 1 || first.tool_calls[0].name != "read_sample" {
        return Ok(ModelTestResult::new(false, "tools", wire, "Model did not invoke the read_sample test tool as requested.", None, started.elapsed().as_millis() as u64));
    }
    let call = &first.tool_calls[0];
    let parsed_args: Value = serde_json::from_str(if call.arguments.trim().is_empty() { "{}" } else { &call.arguments }).unwrap_or(Value::Null);
    if !parsed_args.as_object().is_some_and(|m| m.is_empty()) {
        return Ok(ModelTestResult::new(false, "tools", wire, "Model returned unexpected arguments for read_sample.", None, started.elapsed().as_millis() as u64));
    }
    let call_id = if call.id.is_empty() { "call_probe_1" } else { call.id.as_str() };
    let tool_out = serde_json::to_string(&json!({ "content": sample })).unwrap();
    let turn2_items = if use_resp {
        json!([
            { "role": "user", "content": prompt },
            { "type": "function_call", "call_id": call_id, "name": "read_sample", "arguments": "{}" },
            { "type": "function_call_output", "call_id": call_id, "output": tool_out }
        ])
    } else {
        json!([
            { "role": "user", "content": prompt },
            { "role": "assistant", "content": Value::Null, "tool_calls": [{ "id": call_id, "type": "function", "function": { "name": "read_sample", "arguments": "{}" } }] },
            { "role": "tool", "tool_call_id": call_id, "content": tool_out }
        ])
    };
    let second = send_wire_probe(&base, api_key, use_resp, &wire_payload(use_resp, model, turn2_items, Some((tools, second_choice, false)))).await?;
    let passed = second.tool_calls.is_empty() && second.text.contains(&sample);
    let preview: String = second.text.trim().chars().take(200).collect();
    let msg = if passed { "Tool call and result roundtrip succeeded." } else { "Model did not echo the tool result sample accurately." };
    Ok(ModelTestResult::new(passed, "tools", wire, msg, (!preview.is_empty()).then_some(preview), started.elapsed().as_millis() as u64))
}

fn json_field_present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let _ = serde::de::IgnoredAny::deserialize(d)?;
    Ok(true)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExternalCallLine {
    #[serde(default, deserialize_with = "json_field_present")]
    variant: bool,
    #[serde(flatten)]
    record: ExternalCallRecord,
}

fn push_call_line(raw: &[u8], out: &mut Vec<ExternalCallRecord>) {
    let trimmed = raw.trim_ascii();
    if !trimmed.is_empty() {
        if let Ok(parsed) = serde_json::from_slice::<ExternalCallLine>(trimmed) {
            if !parsed.variant { out.push(parsed.record); }
        }
    }
}

/// Reads up to `limit` most recent non-variant call records via reverse chunked tail scanning.
pub(crate) fn read_recent_external_calls(path: &Path, limit: usize) -> Vec<ExternalCallRecord> {
    let (Ok(mut file), Ok(meta)) = (File::open(path), fs::metadata(path)) else { return Vec::new(); };
    let (mut pos, mut records, mut carry, mut buf) = (meta.len(), Vec::with_capacity(limit), Vec::<u8>::new(), vec![0u8; 64 * 1024]);
    while pos > 0 && records.len() < limit {
        let to_read = (pos as usize).min(buf.len());
        pos -= to_read as u64;
        if file.seek(SeekFrom::Start(pos)).is_err() || file.read_exact(&mut buf[..to_read]).is_err() { break; }
        let mut end = to_read;
        for i in (0..to_read).rev() {
            if buf[i] == b'\n' {
                let seg = &buf[i + 1..end];
                if carry.is_empty() {
                    push_call_line(seg, &mut records);
                } else {
                    let line = [seg, &carry].concat();
                    carry.clear();
                    push_call_line(&line, &mut records);
                }
                if records.len() >= limit { return records; }
                end = i;
            }
        }
        if end > 0 { carry = [&buf[..end], &carry].concat(); }
    }
    if !carry.is_empty() && records.len() < limit { push_call_line(&carry, &mut records); }
    records
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct InventoryCache { prompt_tokens: u64, cached_tokens: u64, unreported_prompt_tokens: u64 }
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct InventoryEntry { count: u64, path: String, cache: Option<InventoryCache> }
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct InventoryFile { updated_at: Option<String>, requests: Vec<InventoryEntry> }

pub(crate) fn read_diagnostics(diagnostics_dir: &Path, connections: &[super::ResolvedConnection]) -> DiagnosticsSnapshot {
    let (inv_path, calls_path) = (diagnostics_dir.join("cloud-request-inventory.json"), diagnostics_dir.join("external-calls.jsonl"));
    let mut snap = DiagnosticsSnapshot {
        inventory_path: inv_path.to_string_lossy().into_owned(),
        calls_path: calls_path.to_string_lossy().into_owned(),
        catalogue_preview: build_catalogue_preview(connections),
        recent_calls: read_recent_external_calls(&calls_path, 50),
        ..Default::default()
    };
    if let Some(parsed) = fs::read_to_string(&inv_path).ok().and_then(|r| serde_json::from_str::<InventoryFile>(&r).ok()) {
        snap.updated_at = parsed.updated_at;
        let mut unreported_prompt_tokens = 0u64;
        for e in parsed.requests {
            snap.total_requests += e.count;
            if e.path.starts_with("/ecpa-external") {
                snap.external_requests += e.count;
                if let Some(c) = e.cache {
                    snap.prompt_tokens += c.prompt_tokens;
                    snap.cached_tokens += c.cached_tokens;
                    unreported_prompt_tokens += c.unreported_prompt_tokens;
                }
            }
        }
        let known_prompt = snap.prompt_tokens.saturating_sub(unreported_prompt_tokens);
        if known_prompt > 0 { snap.cache_hit_rate = snap.cached_tokens as f64 / known_prompt as f64; }
    }
    snap
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::{BodyExt, Full};
    use hyper::body::Bytes;
    use hyper::service::service_fn;
    use hyper::{Request, Response, StatusCode};
    use hyper_util::rt::TokioIo;
    use tokio::net::TcpListener;

    async fn start_mock_openai_server() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let io = TokioIo::new(stream);
                    let service = service_fn(|req: Request<hyper::body::Incoming>| async move {
                        let path = req.uri().path().to_string();
                        let body_bytes = req
                            .into_body()
                            .collect()
                            .await
                            .map(|b| b.to_bytes())
                            .unwrap_or_default();
                        if path == "/v1/models" {
                            let body = json!({
                                "data": [
                                    { "id": "claude-opus-4-6", "context_window": 200000 },
                                    { "id": "gpt-5.4", "supported_reasoning_efforts": ["low", "high"], "context_length": 400000 }
                                ]
                            })
                            .to_string();
                            return Ok::<_, hyper::Error>(
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(body)))
                                    .unwrap(),
                            );
                        }
                        if path == "/v1/chat/completions" {
                            let req_json: Value = serde_json::from_slice(&body_bytes).unwrap_or_default();
                            let messages = req_json["messages"].as_array().cloned().unwrap_or_default();
                            if req_json["model"].as_str().is_some_and(|model| model.starts_with("acp/"))
                                && req_json.get("tools").is_some()
                            {
                                assert_eq!(req_json["tool_choice"], "auto");
                            }
                            let sse = if let Some(tool_msg) = messages.iter().find(|m| m["role"] == "tool") {
                                let content_str = tool_msg["content"].as_str().unwrap_or("");
                                let parsed: Value = serde_json::from_str(content_str).unwrap_or_default();
                                let sample = parsed["content"].as_str().unwrap_or("missing");
                                format!(
                                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                                    json!({"choices":[{"index":0,"delta":{"content":sample}}]}),
                                    json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
                                )
                            } else if req_json.get("tools").is_some() {
                                format!(
                                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                                    json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_sample","arguments":"{}"}}]}}]}),
                                    json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]})
                                )
                            } else {
                                format!(
                                    "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                                    json!({"choices":[{"index":0,"delta":{"content":"OK"}}]}),
                                    json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
                                )
                            };
                            return Ok(Response::builder()
                                .status(StatusCode::OK)
                                .header("content-type", "text/event-stream")
                                .body(Full::new(Bytes::from(sse)))
                                .unwrap());
                        }
                        Ok(Response::builder()
                            .status(StatusCode::NOT_FOUND)
                            .body(Full::new(Bytes::new()))
                            .unwrap())
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(io, service)
                        .await;
                });
            }
        });
        (format!("http://127.0.0.1:{}/v1", addr.port()), handle)
    }

    #[tokio::test]
    async fn discover_chat_and_tool_probe_work_against_mock_cpa_server() {
        let (base_url, handle) = start_mock_openai_server().await;

        let models = discover_models(&base_url, Some("test-key")).await.unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "claude-opus-4-6");
        assert_eq!(models[0].context_tokens, Some(200_000));
        assert_eq!(models[1].id, "gpt-5.4");
        assert_eq!(models[1].reasoning_efforts, vec!["low", "high"]);

        let chat = test_connection_chat(&base_url, "test-key", "claude-opus-4-6", "auto")
            .await
            .unwrap();
        assert!(chat.ok);
        assert_eq!(chat.response_preview.as_deref(), Some("OK"));

        let tools = test_connection_tools(&base_url, "test-key", "claude-opus-4-6", "auto")
            .await
            .unwrap();
        assert!(tools.ok, "tool probe failed: {}", tools.message);

        let acp_tools = test_connection_tools(&base_url, "test-key", "acp/example", "auto")
            .await
            .unwrap();
        assert!(acp_tools.ok, "ACP tool probe failed: {}", acp_tools.message);

        handle.abort();
    }

    #[tokio::test]
    #[ignore = "requires an authenticated local CPA instance and makes real ACP requests"]
    async fn live_acp_tool_probe() {
        let base = std::env::var("ECPA_LIVE_TEST_BASE").expect("Set ECPA_LIVE_TEST_BASE");
        let key = std::env::var("ECPA_LIVE_TEST_KEY").expect("Set ECPA_LIVE_TEST_KEY");
        let model = std::env::var("ECPA_LIVE_TEST_MODEL").expect("Set ECPA_LIVE_TEST_MODEL");
        let result = test_connection_tools(&base, &key, &model, "auto").await.unwrap();
        assert!(result.ok, "ACP tool probe failed: {}", result.message);
    }

    #[test]
    fn normalize_base_url_allows_https_loopback_and_lan_http_only() {
        assert_eq!(normalize_base_url("https://api.openai.com/v1/").unwrap(), "https://api.openai.com/v1");
        assert_eq!(normalize_base_url("http://127.0.0.1:8317/v1").unwrap(), "http://127.0.0.1:8317/v1");
        assert_eq!(normalize_base_url("http://192.168.100.230:8317/v1/").unwrap(), "http://192.168.100.230:8317/v1");
        assert_eq!(normalize_base_url("http://10.0.0.5:11434/v1").unwrap(), "http://10.0.0.5:11434/v1");
        assert_eq!(normalize_base_url("http://172.16.4.2:8080/v1").unwrap(), "http://172.16.4.2:8080/v1");
        assert_eq!(normalize_base_url("http://ollama:11434/v1").unwrap(), "http://ollama:11434/v1");
        assert_eq!(normalize_base_url("http://gpu-box.local:8000/v1").unwrap(), "http://gpu-box.local:8000/v1");
        assert!(normalize_base_url("http://api.openai.com/v1").is_err());
        assert!(normalize_base_url("http://8.8.8.8/v1").is_err());
    }

    #[test]
    fn known_reasoning_efforts_recognizes_vendor_and_prefixed_models() {
        assert_eq!(known_reasoning_efforts("openai/gpt-5.4-2026-01-15"), vec!["none", "low", "medium", "high", "xhigh"]);
        assert_eq!(known_reasoning_efforts("zhipu/glm-5.3-flash"), vec!["low", "high", "max"]);
        assert_eq!(known_reasoning_efforts("deepseek/deepseek-v4"), vec!["none", "low", "high", "max"]);
        assert_eq!(known_reasoning_efforts("moonshot/kimi-k3-preview"), vec!["low", "high", "max"]);
        assert_eq!(known_reasoning_efforts("google/gemini-3.0-flash"), vec!["minimal", "low", "medium", "high"]);
        assert!(known_reasoning_efforts("claude-opus-4-6").is_empty());
    }

    #[test]
    fn catalogue_preview_assigns_placeholders_efforts_and_orchestrator_fields() {
        let conns = vec![
            super::super::ResolvedConnection {
                core: super::super::ConnectionCore {
                    id: "11111111-2222-3333-4444-555555555555".to_string(),
                    source: "cpa".to_string(),
                    model: "gpt-5.4".to_string(),
                    display_name: None,
                    base_url: "http://127.0.0.1:8317/v1".to_string(),
                    wire_mode: "auto".to_string(),
                    context_tokens: 512_000,
                    orchestrator_context_tokens: Some(256_000),
                    orchestrator_only: true,
                    reasoning_efforts: vec!["low".to_string(), "high".to_string()],
                    reasoning_efforts_override: None,
                    supports_images: true,
                    enabled: true,
                },
                api_key: "123456".to_string(),
            },
            super::super::ResolvedConnection {
                core: super::super::ConnectionCore {
                    id: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_string(),
                    source: "cpa".to_string(),
                    model: "gpt-5.4".to_string(),
                    display_name: Some("Bare GPT".to_string()),
                    base_url: "http://127.0.0.1:8317/v1".to_string(),
                    wire_mode: "auto".to_string(),
                    context_tokens: 200_000,
                    orchestrator_context_tokens: None,
                    orchestrator_only: false,
                    reasoning_efforts: vec![],
                    reasoning_efforts_override: Some(vec![]),
                    supports_images: true,
                    enabled: true,
                },
                api_key: "123456".to_string(),
            },
        ];
        let preview = build_catalogue_preview(&conns);
        assert_eq!(preview.len(), 3);
        assert_eq!(preview[0].id, "ecpa-ext-111111112222-low");
        assert_eq!(preview[0].placeholder_model, "MODEL_PLACEHOLDER_M1200");
        assert_eq!(preview[0].display_name, "gpt-5.4 · CPA (Low)");
        assert_eq!(preview[0].max_output_tokens, 128_000);
        assert_eq!(preview[0].max_tokens, 512_000 + 128_000);
        assert_eq!(preview[0].orchestrator_context_tokens, 256_000);
        assert!(preview[0].orchestrator_only);
        assert!(preview[0].supports_images);
        assert!(preview[0].supports_thinking);
        assert_eq!(preview[1].placeholder_model, "MODEL_PLACEHOLDER_M1201");
        // Second connection explicitly overrode reasoning efforts to bare model ([])
        assert_eq!(preview[2].id, "ecpa-ext-aaaaaaaabbbb");
        assert_eq!(preview[2].effort, None);
        assert!(!preview[2].supports_thinking);
        assert_eq!(preview[2].orchestrator_context_tokens, 200_000);
        assert!(!preview[2].orchestrator_only);
    }

    #[test]
    fn reverse_tail_reader_handles_chunk_boundaries_variants_and_malformed_lines() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-tail-jsonl");
        fs::create_dir_all(&root).unwrap();
        let path = root.join("external-calls.jsonl");
        let mut content = String::new();
        for i in 0..800 {
            if i % 5 == 0 {
                content.push_str(&format!(r#"{{"variant":"system","hash":"h{i}","padding":"{}"}}"#, "x".repeat(120)));
                content.push('\n');
            }
            content.push_str(&format!(
                r#"{{"at":"2026-01-01T00:00:00Z","model":"m-{i}","session":"s-{i}","promptTokens":{i},"padding":"{}"}}"#,
                "p".repeat(180)
            ));
            content.push_str(if i % 3 == 0 { "\r\n" } else { "\n" });
        }
        content.push_str("not valid json\n");
        fs::write(&path, &content).unwrap();

        let tail = read_recent_external_calls(&path, 50);
        assert_eq!(tail.len(), 50);
        assert_eq!(tail[0].model.as_deref(), Some("m-799"));
        assert_eq!(tail[49].model.as_deref(), Some("m-750"));

        let _ = fs::remove_dir_all(&root);
    }
}
