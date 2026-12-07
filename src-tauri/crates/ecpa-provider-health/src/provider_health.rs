use chrono::Local;
#[cfg(test)]
use ecpa_core::build_http_client_with_proxy;
use ecpa_core::{
    app_user_agent, effective_agent_api_key, extract_model_catalog_entries,
    fetch_agent_model_payload, format_reqwest_error, is_loopback_host,
    managed_core_loopback_origin, managed_core_tls_enabled, shared_http_client,
    validate_agent_model, GuiConfigFile, GuiConfigState,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

const MAX_PROVIDER_HEALTH_STREAM_BYTES: usize = 256 * 1024;
static PROVIDER_HEALTH_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderHealthProbeRequest {
    pub(crate) url: String,
    pub(crate) header: HashMap<String, String>,
    pub(crate) data: String,
    pub(crate) protocol: String,
    #[serde(default)]
    pub(crate) source_provider: Option<String>,
    #[serde(default)]
    pub(crate) proxy_url: Option<String>,
    pub(crate) timeout_ms: Option<u64>,
    #[serde(default)]
    pub(crate) model: String,
    #[serde(default)]
    pub(crate) source: String,
    #[serde(default)]
    pub(crate) auth_index: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderHealthProbeResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) first_token_latency_ms: Option<u64>,
    pub(crate) response_latency_ms: u64,
    pub(crate) budget_exhausted: bool,
}

#[derive(Default, Clone, Copy)]
struct ProviderHealthUsageTokens {
    input_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    cache_read_tokens: u64,
    total_tokens: u64,
}

#[derive(Default)]
struct SseScanState {
    error: Option<String>,
    has_text: bool,
    has_terminal_success: bool,
    budget_exhausted: bool,
    usage_tokens: ProviderHealthUsageTokens,
}

impl SseScanState {
    fn scan_line(&mut self, protocol: &str, raw: &[u8]) {
        let owned;
        let line = match std::str::from_utf8(raw) {
            Ok(s) => s.trim(),
            Err(_) => {
                owned = String::from_utf8_lossy(raw);
                owned.trim()
            }
        };
        let data = line.strip_prefix("data:").map(str::trim).unwrap_or(line);
        if data.is_empty() || data == "[DONE]" {
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
            return;
        };
        if self.error.is_none()
            && (value.get("error").is_some_and(|e| !e.is_null())
                || value.get("type").and_then(serde_json::Value::as_str) == Some("error"))
        {
            self.error = Some(format!("Upstream returned a health check error: {value}"));
        }
        if protocol == "gemini" {
            if let Some(usage) = value.get("usageMetadata") {
                let u = |k| usage.get(k).and_then(serde_json::Value::as_u64).unwrap_or_default();
                self.usage_tokens.input_tokens = self.usage_tokens.input_tokens.max(u("promptTokenCount"));
                self.usage_tokens.output_tokens = self.usage_tokens.output_tokens.max(u("candidatesTokenCount"));
                self.usage_tokens.reasoning_tokens = self.usage_tokens.reasoning_tokens.max(u("thoughtsTokenCount"));
                self.usage_tokens.cache_read_tokens = self.usage_tokens.cache_read_tokens.max(u("cachedContentTokenCount"));
                self.usage_tokens.total_tokens = self.usage_tokens.total_tokens.max(u("totalTokenCount"));
            }
        }
        if !self.has_text && provider_health_json_has_text(protocol, &value) {
            self.has_text = true;
        }
        if !self.has_terminal_success && provider_health_json_has_terminal_success(protocol, &value) {
            self.has_terminal_success = true;
        }
        if !self.budget_exhausted && provider_health_json_has_budget_exhausted(protocol, &value) {
            self.budget_exhausted = true;
        }
    }
}

/// Single-pass streaming SSE scanner with a moving byte cursor.
/// Parses each completed `\n`-delimited event line at most once (`O(bytes)` total)
/// while still inspecting an incomplete trailing line in real time for low-latency TTFT.
pub(crate) struct SseStreamScanner<'a> {
    protocol: &'a str,
    buffer: Vec<u8>,
    cursor: usize,
    state: SseScanState,
}

impl<'a> SseStreamScanner<'a> {
    pub(crate) fn new(protocol: &'a str) -> Self {
        Self {
            protocol,
            buffer: Vec::new(),
            cursor: 0,
            state: SseScanState::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn scan_all(protocol: &'a str, bytes: &[u8]) -> Self {
        let mut scanner = Self::new(protocol);
        for line in bytes.split(|&b| b == b'\n') {
            scanner.state.scan_line(protocol, line);
        }
        scanner
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<(), String> {
        if self.buffer.len().saturating_add(chunk.len()) > MAX_PROVIDER_HEALTH_STREAM_BYTES {
            return Err(
                "Health check did not receive the model's first token within the limit".to_string(),
            );
        }
        self.buffer.extend_from_slice(chunk);
        while let Some(rel) = self.buffer[self.cursor..].iter().position(|&b| b == b'\n') {
            let end = self.cursor + rel;
            self.state.scan_line(self.protocol, &self.buffer[self.cursor..end]);
            self.cursor = end + 1;
        }
        if self.cursor < self.buffer.len() {
            self.state.scan_line(self.protocol, &self.buffer[self.cursor..]);
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self) {
        if self.cursor < self.buffer.len() {
            self.state.scan_line(self.protocol, &self.buffer[self.cursor..]);
            self.cursor = self.buffer.len();
        }
    }
}

fn value_has_text(value: Option<&serde_json::Value>) -> bool {
    match value {
        Some(serde_json::Value::String(text)) => !text.trim().is_empty(),
        Some(serde_json::Value::Array(items)) => items.iter().any(|i| value_has_text(Some(i))),
        Some(serde_json::Value::Object(obj)) => {
            ["text", "content"].iter().any(|k| value_has_text(obj.get(*k)))
        }
        _ => false,
    }
}

fn array_any_has_text(value: Option<&serde_json::Value>, ptr: &str) -> bool {
    value
        .and_then(serde_json::Value::as_array)
        .is_some_and(|items| items.iter().any(|item| value_has_text(item.pointer(ptr))))
}

fn provider_health_json_has_text(protocol: &str, value: &serde_json::Value) -> bool {
    match protocol {
        "openai-chat" => value.get("choices").and_then(serde_json::Value::as_array).is_some_and(|choices| {
            choices.iter().any(|c| {
                ["/delta/content", "/delta/reasoning_content", "/delta/reasoning", "/delta/thinking", "/message/content"]
                    .iter()
                    .any(|p| value_has_text(c.pointer(p)))
            })
        }),
        "openai-responses" => {
            (matches!(
                value.get("type").and_then(serde_json::Value::as_str),
                Some("response.output_text.delta" | "response.reasoning_text.delta" | "response.reasoning_summary_text.delta")
            ) && value_has_text(value.get("delta")))
                || value.get("output").and_then(serde_json::Value::as_array).is_some_and(|out| {
                    out.iter().any(|item| array_any_has_text(item.get("content"), "/text"))
                })
        }
        "claude" => {
            value_has_text(value.pointer("/delta/text"))
                || value_has_text(value.pointer("/delta/thinking"))
                || array_any_has_text(value.get("content"), "/text")
        }
        "gemini" => value.get("candidates").and_then(serde_json::Value::as_array).is_some_and(|cands| {
            cands.iter().any(|c| array_any_has_text(c.pointer("/content/parts"), "/text"))
        }),
        "interactions" => {
            let event = value.get("event_type").or_else(|| value.get("type")).and_then(serde_json::Value::as_str);
            (matches!(event, Some("step.delta" | "content.delta"))
                && value.pointer("/delta/type").and_then(serde_json::Value::as_str) == Some("text")
                && value_has_text(value.pointer("/delta/text")))
                || (provider_health_json_has_terminal_success(protocol, value)
                    && (value_has_text(value.pointer("/interaction/steps"))
                        || value_has_text(value.pointer("/interaction/outputs"))))
        }
        _ => false,
    }
}

fn provider_health_json_has_terminal_success(protocol: &str, value: &serde_json::Value) -> bool {
    if protocol != "interactions" {
        return false;
    }
    let event = value.get("event_type").or_else(|| value.get("type")).and_then(serde_json::Value::as_str);
    matches!(event, Some("interaction.completed" | "interaction.complete"))
        && value
            .pointer("/interaction/status")
            .is_none_or(|s| matches!(s.as_str(), Some("completed" | "succeeded")))
}

fn provider_health_json_has_budget_exhausted(protocol: &str, value: &serde_json::Value) -> bool {
    if value.get("error").is_some_and(|e| !e.is_null()) {
        return false;
    }
    match protocol {
        "openai-chat" => {
            let capped = value.get("choices").and_then(serde_json::Value::as_array).is_some_and(|cs| {
                cs.iter().any(|c| {
                    matches!(c.get("finish_reason").and_then(serde_json::Value::as_str), Some("length" | "max_tokens"))
                })
            });
            let thoughts = value.pointer("/usage/completion_tokens_details/reasoning_tokens").and_then(serde_json::Value::as_u64).unwrap_or_default();
            let output = value.pointer("/usage/completion_tokens").and_then(serde_json::Value::as_u64);
            capped && thoughts > 0 && output.is_some()
        }
        "gemini" => {
            let capped = value.get("candidates").and_then(serde_json::Value::as_array).is_some_and(|cs| {
                cs.iter().any(|c| c.get("finishReason").and_then(serde_json::Value::as_str) == Some("MAX_TOKENS"))
            });
            let thoughts = value.pointer("/usageMetadata/thoughtsTokenCount").and_then(serde_json::Value::as_u64).unwrap_or_default();
            let total = value.pointer("/usageMetadata/totalTokenCount").and_then(serde_json::Value::as_u64).unwrap_or_default();
            capped && thoughts > 0 && total >= thoughts
        }
        _ => false,
    }
}

#[cfg(test)]
pub(crate) fn provider_health_stream_has_text(protocol: &str, bytes: &[u8]) -> bool {
    SseStreamScanner::scan_all(protocol, bytes).state.has_text
}

#[cfg(test)]
pub(crate) fn provider_health_stream_has_terminal_success(protocol: &str, bytes: &[u8]) -> bool {
    SseStreamScanner::scan_all(protocol, bytes).state.has_terminal_success
}

#[cfg(test)]
pub(crate) fn provider_health_stream_has_budget_exhausted(protocol: &str, bytes: &[u8]) -> bool {
    SseStreamScanner::scan_all(protocol, bytes).state.budget_exhausted
}

fn provider_health_usage_provider(protocol: &str) -> &str {
    match protocol {
        "openai-responses" => "codex",
        "openai-chat" => "openai",
        "claude" | "gemini" | "interactions" => protocol,
        _ => "unknown",
    }
}

fn persist_provider_health_success(
    app: &ecpa_core::runtime::AppHandle,
    request: &ProviderHealthProbeRequest,
    endpoint: &str,
    latency_ms: u64,
    ttft_ms: Option<u64>,
    tokens: ProviderHealthUsageTokens,
) {
    let event = serde_json::json!({
        "timestamp": Local::now().to_rfc3339(),
        "latency_ms": latency_ms,
        "ttft_ms": ttft_ms,
        "source": request.source.as_str(),
        "auth_index": request.auth_index.as_str(),
        "failed": false,
        "provider": request.source_provider.as_deref()
            .filter(|provider| matches!(*provider, "interactions" | "vertex" | "xai" | "meta"))
            .unwrap_or_else(|| provider_health_usage_provider(&request.protocol)),
        "model": request.model.as_str(),
        "executor_type": "DesktopProviderHealthCheck",
        "endpoint": endpoint,
        "generate": false,
        "tokens": {
            "input_tokens": tokens.input_tokens,
            "output_tokens": tokens.output_tokens,
            "reasoning_tokens": tokens.reasoning_tokens,
            "cache_read_tokens": tokens.cache_read_tokens,
            "total_tokens": tokens.total_tokens,
        },
    });
    if let Some(hooks) = app.try_state::<ecpa_core::runtime::RegisteredUsageHooks>() {
        if let Err(error) = hooks.0.persist_local_usage_event(app, "desktop_health_check", event) {
            eprintln!("Failed to save desktop health check usage record: {error}");
        }
    }
}

pub(crate) fn provider_health_content_type_is_streaming(content_type: &str) -> bool {
    let content_type = content_type.to_ascii_lowercase();
    content_type.contains("text/event-stream")
        || content_type.contains("application/x-ndjson")
        || content_type.contains("application/json-seq")
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_core_models(
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>,
    gui_config_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<Vec<CoreHealthModel>, String> {
    remote.agent_operation(target_revision, None, async move {
        let config = gui_config_state.snapshot()?;
        fetch_core_models(config.port, effective_agent_api_key(&config)).await
    }).await
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CoreHealthModel {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

async fn fetch_core_models(port: u16, api_key: &str) -> Result<Vec<CoreHealthModel>, String> {
    parse_core_models(&fetch_agent_model_payload(port, api_key).await?)
}

fn parse_core_models(payload: &serde_json::Value) -> Result<Vec<CoreHealthModel>, String> {
    let entries = extract_model_catalog_entries(payload)?;
    let mut seen = HashSet::with_capacity(entries.len());
    let mut models = Vec::with_capacity(entries.len());
    for entry in entries.iter() {
        let name = entry.as_str()
            .or_else(|| entry.get("id").and_then(serde_json::Value::as_str))
            .or_else(|| entry.get("name").and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| "Local model list contains an invalid model ID".to_string())?;
        // Health checks must keep each ID case-sensitively as published by the inference endpoint.
        if !seen.insert(name.to_string()) {
            continue;
        }
        let display_name = ["display_name", "displayName", "name"].into_iter()
            .find_map(|key| entry.get(key).and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|display| !display.is_empty() && *display != name)
            .map(str::to_string);
        models.push(CoreHealthModel { name: name.to_string(), display_name });
    }
    Ok(models)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn core_health_probe(
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>,
    gui_config_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    model: String,
    timeout_ms: Option<u64>,
) -> Result<ProviderHealthProbeResponse, String> {
    remote.agent_operation(target_revision, None, async move {
        let config = gui_config_state.snapshot()?;
        probe_core_model(&config, &model, timeout_ms).await
    }).await
}

async fn probe_core_model(
    config: &GuiConfigFile,
    model: &str,
    timeout_ms: Option<u64>,
) -> Result<ProviderHealthProbeResponse, String> {
    let model = validate_agent_model(model)?;
    if config.port == 0 {
        return Err("Invalid kernel port".to_string());
    }
    let tls_enabled =
        ecpa_core::remote_cpa::AGENT_ORIGIN.try_with(|_| ()).is_err() && managed_core_tls_enabled();
    let client = shared_http_client("", tls_enabled, false)
        .map_err(|error| format!("Failed to create kernel health check client: {error}"))?;
    let request = ProviderHealthProbeRequest {
        url: format!("{}/v1/chat/completions", managed_core_loopback_origin(config.port)),
        header: HashMap::from([
            ("Authorization".to_string(), format!("Bearer {}", effective_agent_api_key(config))),
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Accept".to_string(), "text/event-stream".to_string()),
        ]),
        data: serde_json::json!({
            "model": model,
            "messages": [{ "role": "user", "content": "Reply with OK." }],
            "max_tokens": 256,
            "stream": true,
        }).to_string(),
        protocol: "openai-chat".to_string(),
        source_provider: None,
        proxy_url: None,
        timeout_ms,
        model,
        source: String::new(),
        auth_index: String::new(),
    };
    execute_health_probe(None, client, request).await
}

fn health_probe_timeout(timeout_ms: Option<u64>) -> Duration {
    Duration::from_millis(timeout_ms.unwrap_or(15_000).clamp(1_000, 120_000))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn provider_health_probe(
    app: ecpa_core::runtime::AppHandle,
    gui_config_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    request: ProviderHealthProbeRequest,
) -> Result<ProviderHealthProbeResponse, String> {
    let url = reqwest::Url::parse(request.url.trim())
        .map_err(|error| format!("Invalid health check URL: {error}"))?;
    let config = gui_config_state.snapshot()?;
    let proxy_url = provider_health_proxy_url(&url, request.proxy_url.as_deref(), &config.proxy_url);
    let client = shared_http_client(proxy_url, false, true)
        .map_err(|error| format!("Failed to create health check client: {error}"))?;
    execute_health_probe(Some(&app), client, request).await
}

fn provider_health_proxy_url<'a>(
    url: &reqwest::Url,
    requested: Option<&'a str>,
    global: &'a str,
) -> &'a str {
    if url.host_str().is_some_and(is_loopback_host) {
        return "";
    }
    let proxy = requested.map(str::trim).filter(|value| !value.is_empty()).unwrap_or(global.trim());
    if proxy.eq_ignore_ascii_case("direct") { "" } else { proxy }
}

pub(crate) async fn execute_health_probe(
    usage_app: Option<&ecpa_core::runtime::AppHandle>,
    client: reqwest::Client,
    request: ProviderHealthProbeRequest,
) -> Result<ProviderHealthProbeResponse, String> {
    let url = reqwest::Url::parse(request.url.trim())
        .map_err(|error| format!("Invalid health check URL: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("Health checks support only HTTP or HTTPS URLs".to_string());
    }
    if !matches!(
        request.protocol.as_str(),
        "openai-chat" | "openai-responses" | "claude" | "gemini" | "interactions"
    ) {
        return Err("Unsupported health check protocol".to_string());
    }
    let endpoint = format!("POST {}", url.path());
    if request.data.len() > 64 * 1024 {
        return Err("Health check request body is too large".to_string());
    }

    let _permit = PROVIDER_HEALTH_SLOTS.acquire().await.map_err(|e| e.to_string())?;
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in &request.header {
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| format!("Invalid health check request header name: {error}"))?;
        let value = reqwest::header::HeaderValue::from_str(value)
            .map_err(|error| format!("Invalid health check request header value: {error}"))?;
        headers.insert(name, value);
    }
    if !headers.contains_key(reqwest::header::USER_AGENT) {
        headers.insert(
            reqwest::header::USER_AGENT,
            reqwest::header::HeaderValue::from_static(app_user_agent()),
        );
    }

    let started_at = Instant::now();
    let timeout = health_probe_timeout(request.timeout_ms);
    let response = client
        .post(url)
        .timeout(timeout)
        .headers(headers)
        .body(request.data.clone())
        .send()
        .await
        .map_err(|error| format_reqwest_error("Health check request failed", &error))?;
    let status = response.status();
    if !status.is_success() {
        let detail = response.text().await.unwrap_or_default();
        let detail = detail.trim();
        return Err(if detail.is_empty() {
            format!("Upstream returned HTTP {}", status.as_u16())
        } else {
            format!("Upstream returned HTTP {}: {}", status.as_u16(), detail)
        });
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !provider_health_content_type_is_streaming(content_type) {
        return Err(
            "Upstream did not return a streaming response; time to first token cannot be measured"
                .to_string(),
        );
    }

    let finish_ok = |first_token_latency_ms: Option<u64>, budget_exhausted: bool, tokens: ProviderHealthUsageTokens| {
        let elapsed_ms = started_at.elapsed().as_millis().max(1) as u64;
        let ttft = first_token_latency_ms.map(|_| elapsed_ms);
        if let Some(app) = usage_app {
            persist_provider_health_success(app, &request, &endpoint, elapsed_ms, ttft, tokens);
        }
        Ok(ProviderHealthProbeResponse {
            first_token_latency_ms: ttft,
            response_latency_ms: elapsed_ms,
            budget_exhausted,
        })
    };

    let mut stream = response.bytes_stream();
    let mut scanner = SseStreamScanner::new(&request.protocol);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .map_err(|error| format_reqwest_error("Failed to read health check stream", &error))?;
        scanner.push(&chunk)?;
        if let Some(error) = scanner.state.error.take() {
            return Err(error);
        }
        if scanner.state.has_text {
            return finish_ok(Some(1), false, scanner.state.usage_tokens);
        }
        if scanner.state.has_terminal_success {
            return finish_ok(None, false, scanner.state.usage_tokens);
        }
    }
    scanner.finish();
    if let Some(error) = scanner.state.error.take() {
        return Err(error);
    }
    if scanner.state.budget_exhausted {
        return finish_ok(None, true, scanner.state.usage_tokens);
    }
    Err("Health check did not receive the model's first token".to_string())
}
