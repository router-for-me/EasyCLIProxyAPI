//! OpenAI-compatible / CPA API model discovery, chat & tool-calling probe,
//! catalogue injection preview, and Cloud Proxy diagnostics reader.

use futures_util::StreamExt;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) const DEFAULT_CONTEXT_TOKENS: u32 = 512_000;
pub(crate) const MIN_CONTEXT_TOKENS: u32 = 8_000;
pub(crate) const MAX_CONTEXT_TOKENS: u32 = 10_000_000;
const OUTPUT_TOKENS: u32 = 32_768;
const GPT_OUTPUT_TOKENS: u32 = 128_000;
const HOST_OUTPUT_RESERVE: u32 = 40_000;
const MODEL_PREFIX: &str = "ecpa-ext-";
const SLOT_FIRST: u32 = 1200;

pub(crate) const VALID_REASONING_EFFORTS: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max",
];

pub(crate) const DEFAULT_REASONING_EFFORTS: &[&str] = &[
    "low", "medium", "high", "xhigh", "max",
];

pub(crate) fn default_reasoning_efforts() -> Vec<String> {
    DEFAULT_REASONING_EFFORTS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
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
    pub max_tokens: u32,
    pub max_output_tokens: u32,
    pub supports_images: bool,
    pub supports_thinking: bool,
}

#[derive(Clone, Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalCallRecord {
    pub at: Option<String>,
    pub model: Option<String>,
    pub session: Option<String>,
    pub request_type: Option<String>,
    pub user_turns: Option<u64>,
    pub system_update: Option<bool>,
    pub prompt_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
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

pub(crate) fn normalize_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let url = reqwest::Url::parse(trimmed)
        .map_err(|_| format!("Invalid model endpoint URL: {trimmed:?}"))?;
    let host = url.host_str().unwrap_or("");
    let is_local = matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]");
    if url.scheme() != "https" && !(url.scheme() == "http" && is_local) {
        return Err("The model endpoint must use HTTPS or loopback HTTP".to_string());
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "The model endpoint must not contain credentials, a query, or a fragment".to_string(),
        );
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

pub(crate) fn normalize_reasoning_efforts(values: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in values {
        let lower = item.trim().to_ascii_lowercase();
        if VALID_REASONING_EFFORTS.contains(&lower.as_str()) && seen.insert(lower.clone()) {
            out.push(lower);
        }
    }
    out
}

pub(crate) fn validate_context_tokens(value: u32) -> Result<u32, String> {
    if !(MIN_CONTEXT_TOKENS..=MAX_CONTEXT_TOKENS).contains(&value) {
        return Err(format!(
            "Context window size must be between {}K and {}K",
            MIN_CONTEXT_TOKENS / 1000,
            MAX_CONTEXT_TOKENS / 1000
        ));
    }
    Ok(value)
}

pub(crate) fn known_reasoning_efforts(model: &str) -> Vec<String> {
    let family = regex::Regex::new(r"-\d{4}-\d{2}-\d{2}$")
        .ok()
        .map(|re| re.replace(model, "").into_owned())
        .unwrap_or_else(|| model.to_string());
    let list: &[&str] = match family.as_str() {
        "gpt-6.2-astra" | "gpt-6.2-sol" | "gpt-6.1-sol" | "gpt-6-astra" => {
            &["low", "medium", "high", "xhigh", "max"]
        }
        "gpt-6.1-terra"
        | "gpt-6-sol"
        | "gpt-6-luna"
        | "gpt-5.6"
        | "gpt-5.6-sol"
        | "gpt-5.6-terra"
        | "gpt-5.6-luna" => &["none", "low", "medium", "high", "xhigh", "max"],
        "gpt-5.5" | "gpt-5.4" | "gpt-5.2" => &["none", "low", "medium", "high", "xhigh"],
        "gpt-5" | "gpt-5-mini" | "gpt-5-nano" => &["minimal", "low", "medium", "high"],
        "o3" | "o3-mini" | "o4-mini" => &["low", "medium", "high"],
        _ => &[],
    };
    list.iter().map(|s| (*s).to_string()).collect()
}

pub(crate) fn uses_responses_api(
    base_url: &str,
    model: &str,
    wire_mode: &str,
    has_tools: bool,
    effort: Option<&str>,
) -> bool {
    match wire_mode {
        "responses" => true,
        "chat_completions" => false,
        _ => {
            let official_openai = reqwest::Url::parse(base_url)
                .ok()
                .is_some_and(|u| u.scheme() == "https" && u.host_str() == Some("api.openai.com"));
            official_openai
                && !known_reasoning_efforts(model).is_empty()
                && (effort.is_some() || has_tools)
        }
    }
}

fn output_tokens_for(model: &str, context_tokens: u32) -> u32 {
    let is_gpt_large = regex::Regex::new(r"(?i)^gpt-([5-9]|\d{2,})")
        .ok()
        .is_some_and(|re| re.is_match(model));
    let limit = if is_gpt_large {
        GPT_OUTPUT_TOKENS
    } else {
        OUTPUT_TOKENS
    };
    limit.min(context_tokens / 2)
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

pub(crate) fn build_catalogue_preview(
    connections: &[super::ResolvedConnection],
) -> Vec<CataloguePreviewEntry> {
    let mut entries = Vec::new();
    let mut slot = SLOT_FIRST;
    for conn in connections {
        if !conn.enabled {
            continue;
        }
        let compact_id: String = conn.id.chars().filter(|&c| c != '-').take(12).collect();
        let group = format!("{MODEL_PREFIX}{compact_id}");
        let host_label = if conn.source == "cpa" {
            "CPA".to_string()
        } else {
            reqwest::Url::parse(&conn.base_url)
                .ok()
                .and_then(|u| {
                    let h = u.host_str()?.to_string();
                    Some(match u.port() {
                        Some(p) => format!("{h}:{p}"),
                        None => h,
                    })
                })
                .unwrap_or_else(|| conn.base_url.clone())
        };
        let base_label = match conn.display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => format!("{name} · {host_label}"),
            None => format!("{} · {host_label}", conn.model),
        };
        let efforts = if !conn.reasoning_efforts.is_empty() {
            conn.reasoning_efforts.clone()
        } else {
            known_reasoning_efforts(&conn.model)
        };
        let context_tokens = conn.context_tokens.clamp(MIN_CONTEXT_TOKENS, MAX_CONTEXT_TOKENS);
        let max_output_tokens = output_tokens_for(&conn.model, context_tokens);
        let max_tokens = context_tokens.saturating_add(max_output_tokens.max(HOST_OUTPUT_RESERVE));

        if efforts.is_empty() {
            entries.push(CataloguePreviewEntry {
                id: group.clone(),
                group_id: group,
                connection_id: conn.id.clone(),
                display_name: base_label,
                placeholder_model: format!("MODEL_PLACEHOLDER_M{slot}"),
                model: conn.model.clone(),
                source: conn.source.clone(),
                effort: None,
                context_tokens,
                max_tokens,
                max_output_tokens,
                supports_images: conn.supports_images,
                supports_thinking: false,
            });
            slot += 1;
        } else {
            for effort in efforts {
                entries.push(CataloguePreviewEntry {
                    id: format!("{group}-{effort}"),
                    group_id: group.clone(),
                    connection_id: conn.id.clone(),
                    display_name: format!("{base_label} ({})", title_case(&effort)),
                    placeholder_model: format!("MODEL_PLACEHOLDER_M{slot}"),
                    model: conn.model.clone(),
                    source: conn.source.clone(),
                    effort: Some(effort),
                    context_tokens,
                    max_tokens,
                    max_output_tokens,
                    supports_images: conn.supports_images,
                    supports_thinking: true,
                });
                slot += 1;
            }
        }
    }
    entries
}

fn build_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("ecpa-antigravity")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("Failed to construct HTTP client: {e}"))
}

pub(crate) async fn discover_models(
    base_url: &str,
    api_key: Option<&str>,
) -> Result<Vec<DiscoveredModel>, String> {
    let base = normalize_base_url(base_url)?;
    let url = format!("{base}/models");
    let client = build_http_client(30)?;
    let mut req = client.get(&url).header(ACCEPT, "application/json");
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {key}"));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Failed to fetch models from {url}: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.get("message"))
                    .or_else(|| v.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default();
        return Err(if detail.is_empty() {
            format!("Failed to fetch models: HTTP {}", status.as_u16())
        } else {
            format!("Failed to fetch models: HTTP {} ({})", status.as_u16(), detail)
        });
    }
    let json: Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid model list JSON: {e}"))?;
    let Some(data) = json.get("data").and_then(Value::as_array) else {
        return Err("Provider returned an unsupported /models response format".to_string());
    };
    let mut map: BTreeMap<String, DiscoveredModel> = BTreeMap::new();
    for item in data {
        let Some(id) = item.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if map.contains_key(id) {
            continue;
        }
        let efforts_raw: Vec<String> = item
            .get("supported_reasoning_efforts")
            .or_else(|| item.get("reasoning_efforts"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let reasoning_efforts = normalize_reasoning_efforts(&efforts_raw);
        let context_tokens = item
            .get("context_window")
            .or_else(|| item.get("context_length"))
            .or_else(|| item.get("max_context_length"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| (MIN_CONTEXT_TOKENS..=MAX_CONTEXT_TOKENS).contains(&n));
        map.insert(
            id.to_string(),
            DiscoveredModel {
                id: id.to_string(),
                reasoning_efforts,
                context_tokens,
            },
        );
    }
    Ok(map.into_values().collect())
}

async fn read_sse_events(resp: reqwest::Response) -> Result<Vec<String>, String> {
    let mut stream = resp.bytes_stream();
    let mut buffer = String::new();
    let mut events = Vec::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("Stream read error: {e}"))?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(pos) = find_sse_boundary(&buffer) {
            let (idx, sep_len) = pos;
            let raw_event = buffer[..idx].to_string();
            buffer.drain(..idx + sep_len);
            let data_lines: Vec<&str> = raw_event
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(|line| line.strip_prefix(' ').unwrap_or(line))
                .collect();
            if !data_lines.is_empty() {
                let joined = data_lines.join("\n");
                if joined == "[DONE]" {
                    return Ok(events);
                }
                events.push(joined);
            }
        }
    }
    if !buffer.trim().is_empty() {
        let data_lines: Vec<&str> = buffer
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect();
        if !data_lines.is_empty() {
            let joined = data_lines.join("\n");
            if joined != "[DONE]" {
                events.push(joined);
            }
        }
    }
    Ok(events)
}

fn find_sse_boundary(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'\r' && bytes[i + 1] == b'\n' {
            if i + 3 < bytes.len() && bytes[i + 2] == b'\r' && bytes[i + 3] == b'\n' {
                return Some((i, 4));
            }
            if i + 2 < bytes.len() && bytes[i + 2] == b'\n' {
                return Some((i, 3));
            }
        } else if bytes[i] == b'\n' {
            if bytes[i + 1] == b'\n' {
                return Some((i, 2));
            }
            if i + 2 < bytes.len() && bytes[i + 1] == b'\r' && bytes[i + 2] == b'\n' {
                return Some((i, 3));
            }
        }
        i += 1;
    }
    None
}

async fn post_sse(
    url: &str,
    api_key: &str,
    payload: &Value,
) -> Result<Vec<String>, String> {
    let client = build_http_client(60)?;
    let mut req = client
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "text/event-stream");
    if !api_key.trim().is_empty() {
        req = req.header(AUTHORIZATION, format!("Bearer {}", api_key.trim()));
    }
    let resp = req
        .json(payload)
        .send()
        .await
        .map_err(|e| format!("Request to {url} failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.get("message"))
                    .or_else(|| v.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default();
        return Err(if detail.is_empty() {
            format!("Model provider returned HTTP {}", status.as_u16())
        } else {
            format!(
                "Model provider returned HTTP {}: {}",
                status.as_u16(),
                detail.chars().take(400).collect::<String>()
            )
        });
    }
    read_sse_events(resp).await
}

#[derive(Default)]
struct ParsedToolCall {
    id: String,
    name: String,
    arguments: String,
}

struct StreamOutcome {
    text: String,
    tool_calls: Vec<ParsedToolCall>,
    finish_reason: Option<String>,
}

fn parse_chat_completions_events(events: &[String]) -> Result<StreamOutcome, String> {
    let mut text = String::new();
    let mut calls: BTreeMap<usize, ParsedToolCall> = BTreeMap::new();
    let mut finish_reason = None;

    for data in events {
        let event: Value = serde_json::from_str(data)
            .map_err(|_| "Model provider returned invalid JSON in SSE stream".to_string())?;
        if let Some(err) = event.get("error") {
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Stream error");
            return Err(format!("Model provider reported a stream error: {msg}"));
        }
        let choice = event
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|c| matches!(c.get("index").and_then(Value::as_u64), None | Some(0)))
            });
        if let Some(choice) = choice {
            if let Some(delta) = choice.get("delta") {
                if let Some(c) = delta.get("content").and_then(Value::as_str) {
                    text.push_str(c);
                }
                if let Some(r) = delta.get("refusal").and_then(Value::as_str) {
                    text.push_str(r);
                }
                if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let entry = calls.entry(idx).or_default();
                        if let Some(id) = tc.get("id").and_then(Value::as_str) {
                            entry.id.push_str(id);
                        }
                        if let Some(func) = tc.get("function") {
                            if let Some(name) = func.get("name").and_then(Value::as_str) {
                                entry.name.push_str(name);
                            }
                            if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                                entry.arguments.push_str(args);
                            }
                        }
                    }
                }
            }
            if let Some(fr) = choice.get("finish_reason").and_then(Value::as_str) {
                finish_reason = Some(fr.to_string());
            }
        }
    }
    Ok(StreamOutcome {
        text,
        tool_calls: calls.into_values().collect(),
        finish_reason,
    })
}

fn parse_responses_events(events: &[String]) -> Result<StreamOutcome, String> {
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    let mut finish_reason = None;

    for data in events {
        let event: Value = serde_json::from_str(data)
            .map_err(|_| "Model provider returned invalid JSON in Responses SSE stream".to_string())?;
        match event.get("type").and_then(Value::as_str) {
            Some("response.output_text.delta" | "response.refusal.delta") => {
                if let Some(d) = event.get("delta").and_then(Value::as_str) {
                    text.push_str(d);
                }
            }
            Some("response.completed" | "response.incomplete") => {
                if let Some(resp) = event.get("response") {
                    finish_reason = resp
                        .get("status")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    if let Some(outputs) = resp.get("output").and_then(Value::as_array) {
                        for item in outputs {
                            if item.get("type").and_then(Value::as_str) == Some("function_call") {
                                tool_calls.push(ParsedToolCall {
                                    id: item
                                        .get("call_id")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string(),
                                    name: item
                                        .get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string(),
                                    arguments: item
                                        .get("arguments")
                                        .and_then(Value::as_str)
                                        .unwrap_or("{}")
                                        .to_string(),
                                });
                            }
                        }
                    }
                }
            }
            Some("response.failed" | "error") => {
                let msg = event
                    .get("error")
                    .or_else(|| event.get("response").and_then(|r| r.get("error")))
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Responses API stream error");
                return Err(format!("Model provider reported a response error: {msg}"));
            }
            _ => {}
        }
    }
    Ok(StreamOutcome {
        text,
        tool_calls,
        finish_reason,
    })
}

pub(crate) async fn test_connection_chat(
    base_url: &str,
    api_key: &str,
    model: &str,
    wire_mode: &str,
) -> Result<ModelTestResult, String> {
    let base = normalize_base_url(base_url)?;
    let use_responses = uses_responses_api(&base, model, wire_mode, false, None);
    let wire_used = if use_responses {
        "responses"
    } else {
        "chat_completions"
    };
    let started = Instant::now();
    let outcome = if use_responses {
        let payload = json!({
            "model": model,
            "input": [{ "role": "user", "content": "Reply with OK." }],
            "store": false,
            "stream": true
        });
        let events = post_sse(&format!("{base}/responses"), api_key, &payload).await?;
        parse_responses_events(&events)?
    } else {
        let payload = json!({
            "model": model,
            "messages": [{ "role": "user", "content": "Reply with OK." }],
            "stream": true
        });
        let events = post_sse(&format!("{base}/chat/completions"), api_key, &payload).await?;
        parse_chat_completions_events(&events)?
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    if outcome.finish_reason.is_none() {
        return Ok(ModelTestResult {
            ok: false,
            mode: "chat".to_string(),
            wire_used: wire_used.to_string(),
            message: "Model stream ended before a finish event.".to_string(),
            response_preview: None,
            latency_ms,
        });
    }
    let trimmed = outcome.text.trim();
    if trimmed.is_empty() {
        return Ok(ModelTestResult {
            ok: false,
            mode: "chat".to_string(),
            wire_used: wire_used.to_string(),
            message: "Provider returned no text content.".to_string(),
            response_preview: None,
            latency_ms,
        });
    }
    let preview: String = trimmed.chars().take(200).collect();
    Ok(ModelTestResult {
        ok: true,
        mode: "chat".to_string(),
        wire_used: wire_used.to_string(),
        message: preview.clone(),
        response_preview: Some(preview),
        latency_ms,
    })
}

/// Verifies a full 2-turn tool call + tool result roundtrip against the target model.
pub(crate) async fn test_connection_tools(
    base_url: &str,
    api_key: &str,
    model: &str,
    wire_mode: &str,
) -> Result<ModelTestResult, String> {
    let base = normalize_base_url(base_url)?;
    let use_responses = uses_responses_api(&base, model, wire_mode, true, None);
    let wire_used = if use_responses {
        "responses"
    } else {
        "chat_completions"
    };
    let started = Instant::now();
    let mut rand_bytes = [0u8; 8];
    getrandom::fill(&mut rand_bytes).map_err(|e| format!("Failed to generate probe token: {e}"))?;
    let hex: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let sample = format!("ecpa-probe-{hex}");

    let prompt = "Call read_sample, then reply with the exact text returned by the tool.";
    // The ACP bridge accepts automatic tool selection. The probe verifies the
    // actual call and result below rather than requiring an unsupported mode.
    // Keep the tool list active on the second turn so the pending ACP session
    // continues with the same tool identity.
    let acp = model.starts_with("acp/");
    let first_tool_choice = if acp { "auto" } else { "required" };
    let second_tool_choice = if acp { "auto" } else { "none" };

    // Turn 1: require calling read_sample
    let first = if use_responses {
        let payload = json!({
            "model": model,
            "input": [{ "role": "user", "content": prompt }],
            "tools": [{
                "type": "function",
                "name": "read_sample",
                "description": "Read the short text generated for this connection test.",
                "parameters": { "type": "object", "properties": {} },
                "strict": false
            }],
            "tool_choice": first_tool_choice,
            "parallel_tool_calls": false,
            "store": false,
            "stream": true
        });
        let events = post_sse(&format!("{base}/responses"), api_key, &payload).await?;
        parse_responses_events(&events)?
    } else {
        let payload = json!({
            "model": model,
            "messages": [{ "role": "user", "content": prompt }],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "read_sample",
                    "description": "Read the short text generated for this connection test.",
                    "parameters": { "type": "object", "properties": {} }
                }
            }],
            "tool_choice": first_tool_choice,
            "stream": true
        });
        let events = post_sse(&format!("{base}/chat/completions"), api_key, &payload).await?;
        parse_chat_completions_events(&events)?
    };

    if first.tool_calls.len() != 1 || first.tool_calls[0].name != "read_sample" {
        return Ok(ModelTestResult {
            ok: false,
            mode: "tools".to_string(),
            wire_used: wire_used.to_string(),
            message: "Model did not invoke the read_sample test tool as requested.".to_string(),
            response_preview: None,
            latency_ms: started.elapsed().as_millis() as u64,
        });
    }
    let call = &first.tool_calls[0];
    let parsed_args: Value =
        serde_json::from_str(if call.arguments.trim().is_empty() { "{}" } else { &call.arguments })
            .unwrap_or(Value::Null);
    if !parsed_args.as_object().is_some_and(|m| m.is_empty()) {
        return Ok(ModelTestResult {
            ok: false,
            mode: "tools".to_string(),
            wire_used: wire_used.to_string(),
            message: "Model returned unexpected arguments for read_sample.".to_string(),
            response_preview: None,
            latency_ms: started.elapsed().as_millis() as u64,
        });
    }
    let call_id = if call.id.is_empty() {
        "call_probe_1".to_string()
    } else {
        call.id.clone()
    };

    // Turn 2: return tool result and verify exact echo
    let second = if use_responses {
        let payload = json!({
            "model": model,
            "input": [
                { "role": "user", "content": prompt },
                {
                    "type": "function_call",
                    "call_id": call_id,
                    "name": "read_sample",
                    "arguments": "{}"
                },
                {
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": serde_json::to_string(&json!({ "content": sample })).unwrap()
                }
            ],
            "tools": [{
                "type": "function",
                "name": "read_sample",
                "description": "Read the short text generated for this connection test.",
                "parameters": { "type": "object", "properties": {} },
                "strict": false
            }],
            "tool_choice": second_tool_choice,
            "store": false,
            "stream": true
        });
        let events = post_sse(&format!("{base}/responses"), api_key, &payload).await?;
        parse_responses_events(&events)?
    } else {
        let payload = json!({
            "model": model,
            "messages": [
                { "role": "user", "content": prompt },
                {
                    "role": "assistant",
                    "content": Value::Null,
                    "tool_calls": [{
                        "id": call_id,
                        "type": "function",
                        "function": { "name": "read_sample", "arguments": "{}" }
                    }]
                },
                {
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": serde_json::to_string(&json!({ "content": sample })).unwrap()
                }
            ],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "read_sample",
                    "description": "Read the short text generated for this connection test.",
                    "parameters": { "type": "object", "properties": {} }
                }
            }],
            "tool_choice": second_tool_choice,
            "stream": true
        });
        let events = post_sse(&format!("{base}/chat/completions"), api_key, &payload).await?;
        parse_chat_completions_events(&events)?
    };

    let latency_ms = started.elapsed().as_millis() as u64;
    let passed = second.tool_calls.is_empty() && second.text.contains(&sample);
    let preview: String = second.text.trim().chars().take(200).collect();
    Ok(ModelTestResult {
        ok: passed,
        mode: "tools".to_string(),
        wire_used: wire_used.to_string(),
        message: if passed {
            "Tool call and result roundtrip succeeded.".to_string()
        } else {
            "Model did not echo the tool result sample accurately.".to_string()
        },
        response_preview: if preview.is_empty() { None } else { Some(preview) },
        latency_ms,
    })
}

pub(crate) fn read_diagnostics(
    diagnostics_dir: &Path,
    connections: &[super::ResolvedConnection],
) -> DiagnosticsSnapshot {
    let inventory_path = diagnostics_dir.join("cloud-request-inventory.json");
    let calls_path = diagnostics_dir.join("external-calls.jsonl");
    let mut snapshot = DiagnosticsSnapshot {
        inventory_path: inventory_path.to_string_lossy().into_owned(),
        calls_path: calls_path.to_string_lossy().into_owned(),
        catalogue_preview: build_catalogue_preview(connections),
        ..Default::default()
    };

    if let Ok(raw) = fs::read_to_string(&inventory_path) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
            snapshot.updated_at = parsed
                .get("updatedAt")
                .and_then(Value::as_str)
                .map(str::to_string);
            if let Some(requests) = parsed.get("requests").and_then(Value::as_array) {
                for entry in requests {
                    let count = entry.get("count").and_then(Value::as_u64).unwrap_or(0);
                    snapshot.total_requests += count;
                    let path = entry.get("path").and_then(Value::as_str).unwrap_or("");
                    if path.starts_with("/ecpa-external") {
                        snapshot.external_requests += count;
                        if let Some(cache) = entry.get("cache") {
                            snapshot.prompt_tokens +=
                                cache.get("promptTokens").and_then(Value::as_u64).unwrap_or(0);
                            snapshot.cached_tokens +=
                                cache.get("cachedTokens").and_then(Value::as_u64).unwrap_or(0);
                        }
                    }
                }
            }
            if snapshot.prompt_tokens > 0 {
                snapshot.cache_hit_rate =
                    snapshot.cached_tokens as f64 / snapshot.prompt_tokens as f64;
            }
        }
    }

    if let Ok(raw) = fs::read_to_string(&calls_path) {
        let mut records = Vec::new();
        for line in raw.lines().rev() {
            if records.len() >= 50 {
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if v.get("variant").is_some() {
                continue;
            }
            records.push(ExternalCallRecord {
                at: v.get("at").and_then(Value::as_str).map(str::to_string),
                model: v.get("model").and_then(Value::as_str).map(str::to_string),
                session: v.get("session").and_then(Value::as_str).map(str::to_string),
                request_type: v
                    .get("requestType")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                user_turns: v.get("userTurns").and_then(Value::as_u64),
                system_update: v.get("systemUpdate").and_then(Value::as_bool),
                prompt_tokens: v.get("promptTokens").and_then(Value::as_u64),
                cached_tokens: v.get("cachedTokens").and_then(Value::as_u64),
                cache_write_tokens: v.get("cacheWriteTokens").and_then(Value::as_u64),
            });
        }
        snapshot.recent_calls = records;
    }

    snapshot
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
                            let req_json: Value =
                                serde_json::from_slice(&body_bytes).unwrap_or_default();
                            let messages = req_json["messages"].as_array().cloned().unwrap_or_default();
                            if req_json["model"].as_str().is_some_and(|model| model.starts_with("acp/"))
                                && req_json.get("tools").is_some()
                            {
                                assert_eq!(req_json["tool_choice"], "auto");
                            }
                            let sse = if let Some(tool_msg) =
                                messages.iter().find(|m| m["role"] == "tool")
                            {
                                let content_str = tool_msg["content"].as_str().unwrap_or("");
                                let parsed: Value =
                                    serde_json::from_str(content_str).unwrap_or_default();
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
    fn catalogue_preview_assigns_placeholders_and_efforts() {
        let conns = vec![super::super::ResolvedConnection {
            id: "11111111-2222-3333-4444-555555555555".to_string(),
            source: "cpa".to_string(),
            model: "gpt-5.4".to_string(),
            display_name: None,
            base_url: "http://127.0.0.1:8317/v1".to_string(),
            api_key: "123456".to_string(),
            wire_mode: "auto".to_string(),
            context_tokens: 512_000,
            reasoning_efforts: vec!["low".to_string(), "high".to_string()],
            supports_images: true,
            enabled: true,
        }];
        let preview = build_catalogue_preview(&conns);
        assert_eq!(preview.len(), 2);
        assert_eq!(preview[0].id, "ecpa-ext-111111112222-low");
        assert_eq!(preview[0].placeholder_model, "MODEL_PLACEHOLDER_M1200");
        assert_eq!(preview[0].display_name, "gpt-5.4 · CPA (Low)");
        assert_eq!(preview[0].max_output_tokens, 128_000);
        assert_eq!(preview[0].max_tokens, 512_000 + 128_000);
        assert!(preview[0].supports_images);
        assert!(preview[0].supports_thinking);
        assert_eq!(preview[1].placeholder_model, "MODEL_PLACEHOLDER_M1201");
    }
}
