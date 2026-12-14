use super::*;

fn health_framed_text() -> &'static str {
    r#"{"choices":[{"delta":{"content":"你好"}}]}"#
}

#[test]
fn health_stream_frames_multiline_sse_data() {
    for newline in ["\n", "\r\n", "\r"] {
        let body = ["data: {", r#"data: "choices":[{"delta":{"content":"你好"}}]"#, "data: }", "", ""].join(newline);
        let mut scanner = SseStreamScanner::new("openai-chat");
        scanner.push(body.as_bytes()).unwrap();
        scanner.finish();
        assert!(scanner.state.has_text, "line ending {newline:?}");
    }
}

#[test]
fn health_stream_frames_carriage_return_lines() {
    let body = format!("event: message\rdata: {}\r\r", health_framed_text());
    let mut scanner = SseStreamScanner::new("openai-chat");
    scanner.push(body.as_bytes()).unwrap();
    assert!(scanner.state.has_text);
}

#[test]
fn health_stream_frames_bom_prefixed_sse() {
    let body = format!("\u{feff}data: {}\n\n", health_framed_text());
    let mut scanner = SseStreamScanner::new("openai-chat");
    scanner.push(body.as_bytes()).unwrap();
    assert!(scanner.state.has_text);
}

#[test]
fn health_stream_frames_json_text_sequences() {
    for text in [health_framed_text().to_string(), serde_json::to_string_pretty(&serde_json::from_str::<serde_json::Value>(health_framed_text()).unwrap()).unwrap()] {
        let body = format!("\u{1e}{{\"choices\":[]}}\n\u{1e}{text}\n");
        let mut scanner = SseStreamScanner::new("openai-chat");
        scanner.push(body.as_bytes()).unwrap();
        scanner.finish();
        assert!(scanner.state.has_text, "record {text}");
    }
}

#[test]
fn health_stream_frames_multiline_errors() {
    let mut scanner = SseStreamScanner::new("openai-chat");
    scanner.push(b"data: {\"error\":\ndata: {\"message\":\"denied\"}}\n\n").unwrap();
    assert!(scanner.state.error.as_deref().is_some_and(|error| error.contains("denied")));
}

#[test]
fn health_stream_frames_all_byte_boundaries() {
    let bodies = [
        format!("data: {{\n{}\ndata: }}\n\n", r#"data: "choices":[{"delta":{"content":"你好"}}]"#),
        format!("\u{feff}data: {}\r\n\r\n", health_framed_text()),
        format!("event: message\rdata: {}\r\r", health_framed_text()),
        format!("\u{1e}{}\n", health_framed_text()),
    ];
    for body in bodies {
        let mut scanner = SseStreamScanner::new("openai-chat");
        for byte in body.as_bytes() { scanner.push(std::slice::from_ref(byte)).unwrap(); }
        scanner.finish();
        assert!(scanner.state.has_text, "stream {body:?}");
    }
}

#[test]
fn health_stream_frames_preserves_unterminated_token_preview() {
    let mut scanner = SseStreamScanner::new("openai-chat");
    scanner.push(format!("data: {}", health_framed_text()).as_bytes()).unwrap();
    assert!(scanner.state.has_text);
}

#[test]
fn health_stream_frames_resets_data_at_event_boundaries() {
    let mut scanner = SseStreamScanner::new("openai-chat");
    scanner.push(b"data: {\"choices\":\n\ndata: [{\"delta\":{\"content\":\"wrong\"}}]}\n\n").unwrap();
    assert!(!scanner.state.has_text);
}

#[test]
fn health_stream_frames_enforces_existing_size_limit() {
    let mut scanner = SseStreamScanner::new("openai-chat");
    assert!(scanner.push(&vec![b'x'; MAX_PROVIDER_HEALTH_STREAM_BYTES + 1]).is_err());
}

#[tokio::test]
async fn health_probe_framing_works_through_http_response() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (content_type, body) in [
        ("text/event-stream", format!("data: {{\ndata: \"choices\":[{{\"delta\":{{\"content\":\"hello\"}}}}]\ndata: }}\n\n")),
        ("text/event-stream", format!("event: message\rdata: {}\r\r", health_framed_text())),
        ("application/json-seq", format!("\u{1e}{}\n", health_framed_text())),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/probe", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut chunk = [0; 4096];
                let count = socket.read(&mut chunk).await.unwrap();
                assert!(count > 0, "request closed before its body");
                request.extend_from_slice(&chunk[..count]);
                if let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") {
                    if request.len() >= end + 4 + 2 { break; }
                }
            }
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let result = execute_health_probe(None, reqwest::Client::builder().no_proxy().build().unwrap(), ProviderHealthProbeRequest {
            url, header: HashMap::new(), data: "{}".into(), protocol: "openai-chat".into(),
            source_provider: None, proxy_url: None, timeout_ms: Some(1000), model: "fixture".into(),
            source: String::new(), auth_index: String::new(), probe_group: None,
        }).await;
        server.await.unwrap();
        let response = result.unwrap_or_else(|error| panic!("{content_type}: {error}"));
        assert!(response.first_token_latency_ms.is_some());
    }
}
use ecpa_core::GuiApiKeyEntry;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn provider_proxy_override_preserves_direct_and_global_inheritance() {
    let upstream = reqwest::Url::parse("https://provider.invalid/v1/responses").unwrap();
    let global = "http://127.0.0.1:18080";
    assert_eq!(provider_health_proxy_url(&upstream, None, global), global);
    assert_eq!(provider_health_proxy_url(&upstream, Some("  "), global), global);
    assert_eq!(provider_health_proxy_url(&upstream, Some(" direct "), global), "");
    assert_eq!(provider_health_proxy_url(&upstream, Some("socks5://127.0.0.1:19080"), global), "socks5://127.0.0.1:19080");
    let local = reqwest::Url::parse("http://127.0.0.1:8317/v1/responses").unwrap();
    assert_eq!(provider_health_proxy_url(&local, None, global), "");
}

#[tokio::test]
async fn provider_health_uses_request_proxy_instead_of_global_proxy() {
    let (port, server) = mock_core_response("200 OK", "text/event-stream", "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"OK\"}]}}]}\n\n", "").await;
    let request: ProviderHealthProbeRequest = serde_json::from_value(serde_json::json!({
        "url": "http://provider.invalid/v1beta/models/test:streamGenerateContent?alt=sse",
        "header": {}, "data": "{}", "protocol": "gemini",
        "proxyUrl": format!("http://127.0.0.1:{port}"),
    })).unwrap();
    let url = reqwest::Url::parse(&request.url).unwrap();
    let selected = provider_health_proxy_url(&url, request.proxy_url.as_deref(), "http://127.0.0.1:1");
    let client = build_http_client_with_proxy(reqwest::Client::builder().timeout(Duration::from_secs(3)), selected, "proxy test").unwrap();
    assert!(execute_health_probe(None, client, request).await.unwrap().first_token_latency_ms.is_some());
    let wire_request = server.await.unwrap();
    assert!(wire_request.starts_with("POST http://provider.invalid/v1beta/models/test:streamGenerateContent?alt=sse HTTP/1.1"));
}

async fn mock_core_response(
    status: &str,
    content_type: &str,
    initial_body: &str,
    delayed_body: &str,
) -> (u16, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{initial_body}",
        initial_body.len() + delayed_body.len(),
    );
    let delayed_body = delayed_body.to_string();
    let server = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut received = Vec::new();
            loop {
                let mut chunk = [0; 2048];
                let size = socket.read(&mut chunk).await.unwrap();
                assert!(size > 0, "request ended before its body");
                received.extend_from_slice(&chunk[..size]);
                let Some(end) = received.windows(4).position(|window| window == b"\r\n\r\n") else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&received[..end]);
                let length = headers.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                }).unwrap_or(0);
                if received.len() >= end + 4 + length {
                    break;
                }
            }
            socket.write_all(head.as_bytes()).await.unwrap();
            if !delayed_body.is_empty() {
                tokio::time::sleep(Duration::from_millis(60)).await;
                let _ = socket.write_all(delayed_body.as_bytes()).await;
            }
            String::from_utf8(received).unwrap()
        }).await.expect("mock kernel timed out")
    });
    (port, server)
}

fn probe_config(port: u16) -> GuiConfigFile {
    GuiConfigFile {
        port,
        api_keys: vec![
            GuiApiKeyEntry { key: " ".to_string(), remark: String::new() },
            GuiApiKeyEntry { key: " test-client-access-key ".to_string(), remark: String::new() },
        ],
        management_secret_key: "must-never-be-used-for-inference".to_string(),
        // A local kernel probe must succeed independently of upstream proxy settings.
        proxy_url: "http://127.0.0.1:1".to_string(),
        ..GuiConfigFile::default()
    }
}

#[tokio::test]
async fn core_health_probe_uses_local_inference_key_and_waits_for_model_text() {
    let metadata = "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n";
    let text = "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n";
    let (port, server) = mock_core_response("200 OK", "text/event-stream", metadata, text).await;
    let result = probe_core_model(&probe_config(port), "  custom/model-alias  ", Some(2_000))
        .await.unwrap();
    assert!(result.first_token_latency_ms.unwrap() >= 50);
    assert_eq!(result.first_token_latency_ms, Some(result.response_latency_ms));
    let request = server.await.unwrap();
    assert!(request.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    assert!(request.to_ascii_lowercase().contains("authorization: bearer test-client-access-key\r\n"));
    assert!(!request.contains("must-never-be-used-for-inference"));
    let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["model"], "custom/model-alias");
    assert_eq!(body["stream"], true);
    assert_eq!(body["max_tokens"], 256);
    assert_eq!(body["messages"][0]["role"], "user");
    let payload = serde_json::to_value(result).unwrap();
    assert!(payload["firstTokenLatencyMs"].as_u64().is_some());
    assert!(payload["responseLatencyMs"].as_u64().is_some());
    assert_eq!(payload["budgetExhausted"], false);
}

#[tokio::test]
async fn core_health_probe_rejects_http_errors_redirects_and_empty_streams() {
    for (status, content_type, body, expected) in [
        ("401 Unauthorized", "application/json", "access denied", "HTTP 401"),
        ("200 OK", "application/json", "{\"choices\":[]}", "streaming response"),
        ("200 OK", "text/event-stream", "data: [DONE]\n\n", "first token"),
        ("429 Too Many Requests", "application/json", r#"{"error":{"message":"quota exceeded"}}"#, "HTTP 429"),
        ("200 OK", "text/event-stream", "data: {\"error\":{\"message\":\"upstream unavailable\"}}\n\n", "upstream unavailable"),
        ("200 OK", "text/event-stream", "data: {\"usage\":{\"completion_tokens\":3,\"completion_tokens_details\":{\"reasoning_tokens\":13}}}\n\n", "first token"),
        ("302 Found\r\nLocation: http://127.0.0.1:1/v1/chat/completions", "text/plain", "", "HTTP 302"),
    ] {
        let (port, server) = mock_core_response(status, content_type, body, "").await;
        let error = probe_core_model(&probe_config(port), "test-model", Some(2_000)).await.err().unwrap();
        assert!(error.contains(expected), "unexpected probe error: {error}");
        server.await.unwrap();
    }
}

#[tokio::test]
async fn core_health_probe_rejects_invalid_model_and_port_without_a_request() {
    let config = probe_config(0);
    for model in ["", "  ", "bad\nmodel", &"a".repeat(241)] {
        let error = probe_core_model(&config, model, None).await.err().unwrap();
        assert!(error.contains("model"), "unexpected validation error: {error}");
    }
    assert!(probe_core_model(&config, "valid-model", None).await.err().unwrap().contains("port"));
}

#[tokio::test]
async fn core_health_model_list_preserves_all_provider_models() {
    let body = r#"{"data":[{"id":"gpt-test"},{"id":"claude-test"},{"id":"gemini-test"},{"id":"custom-alias"},{"id":"Foo","alias":"metadata-alias"},{"id":"foo"},{"id":"Foo"}]}"#;
    let (port, server) = mock_core_response("200 OK", "application/json", body, "").await;
    let config = probe_config(port);
    let models = fetch_core_models(config.port, effective_agent_api_key(&config)).await.unwrap();
    assert_eq!(models.iter().map(|model| model.name.as_str()).collect::<Vec<_>>(),
        vec!["gpt-test", "claude-test", "gemini-test", "custom-alias", "Foo", "foo"]);
    let request = server.await.unwrap();
    assert!(request.starts_with("GET /v1/models HTTP/1.1\r\n"));
    assert!(request.to_ascii_lowercase().contains("authorization: bearer test-client-access-key\r\n"));
    assert!(!request.contains("must-never-be-used-for-inference"));
}

#[test]
fn core_health_probe_timeout_is_bounded() {
    assert_eq!(health_probe_timeout(None), Duration::from_secs(15));
    assert_eq!(health_probe_timeout(Some(0)), Duration::from_secs(1));
    assert_eq!(health_probe_timeout(Some(u64::MAX)), Duration::from_secs(120));
}

#[test]
fn core_model_parser_keeps_public_ids_without_agent_alias_rewrites() {
    let models = parse_core_models(&serde_json::json!({ "data": [
        { "id": "Foo", "name": "Display Foo", "alias": "never-use-this-alias" },
        { "id": "foo", "displayName": "Lowercase foo" },
        { "id": "Foo", "displayName": "duplicate" },
        { "name": "legacy-model", "alias": "legacy-alias" },
    ] })).unwrap();
    assert_eq!(serde_json::to_value(models).unwrap(), serde_json::json!([
        { "name": "Foo", "displayName": "Display Foo" },
        { "name": "foo", "displayName": "Lowercase foo" },
        { "name": "legacy-model" },
    ]));
    let catalog = parse_core_models(&serde_json::json!({ "models": {
        "public-id": { "alias": "private-alias", "display_name": "Public model" },
    } })).unwrap();
    assert_eq!(catalog[0].name, "public-id");
    assert!(parse_core_models(&serde_json::json!({ "data": [{}] })).is_err());
    assert!(parse_core_models(&serde_json::json!({ "data": null })).is_err());
    assert!(parse_core_models(&serde_json::json!({ "data": [] })).unwrap().is_empty());
}

#[tokio::test]
async fn core_health_probe_reports_recorded_16_token_budget_exhaustion_without_ttft() {
    let initial = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":";
    let terminal = "[{\"index\":0,\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"completion_tokens\":3,\"completion_tokens_details\":{\"reasoning_tokens\":13},\"total_tokens\":51}}\n\ndata: [DONE]\n\n";
    let (port, server) = mock_core_response("200 OK", "text/event-stream", initial, terminal).await;
    let result = probe_core_model(&probe_config(port), "aistudio/gemini-4-hydrogen", Some(2_000)).await.unwrap();
    assert!(result.budget_exhausted);
    assert!(result.first_token_latency_ms.is_none());
    assert!(result.response_latency_ms >= 50);
    let wire = server.await.unwrap();
    let body: serde_json::Value = serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["model"], "aistudio/gemini-4-hydrogen");
    assert_eq!(body["max_tokens"], 256);
    assert_eq!(body["stream"], true);
    let payload = serde_json::to_value(result).unwrap();
    assert_eq!(payload["budgetExhausted"], true);
    assert!(payload.get("firstTokenLatencyMs").is_none());
}

#[tokio::test]
async fn core_health_probe_accepts_recorded_256_token_text_response() {
    let initial = "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n";
    let terminal = "data: {\"choices\":[{\"delta\":{\"content\":\"OK.\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let (port, server) = mock_core_response("200 OK", "text/event-stream", initial, terminal).await;
    let result = probe_core_model(&probe_config(port), "aistudio/gemini-4-hydrogen", Some(2_000)).await.unwrap();
    assert!(!result.budget_exhausted);
    assert!(result.first_token_latency_ms.unwrap() >= 50);
    let wire = server.await.unwrap();
    let body: serde_json::Value = serde_json::from_str(wire.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["max_tokens"], 256);
}

#[tokio::test]
async fn core_health_probe_classifies_both_completion_usage_shapes_as_budget_exhausted() {
    for finish_reason in ["max_tokens", "length"] {
        for completion_tokens in [3, 13, 16] {
            let body = format!("data: {}\n\ndata: [DONE]\n\n", serde_json::json!({
                "choices": [{ "delta": {}, "finish_reason": finish_reason }],
                "usage": { "completion_tokens": completion_tokens, "completion_tokens_details": { "reasoning_tokens": 13 } },
            }));
            let (port, server) = mock_core_response("200 OK", "text/event-stream", &body, "").await;
            let result = probe_core_model(&probe_config(port), "gemini-thinking", Some(2_000)).await.unwrap();
            assert!(result.budget_exhausted);
            assert!(result.first_token_latency_ms.is_none());
            server.await.unwrap();
        }
    }
}

#[test]
fn openai_budget_exhaustion_requires_terminal_choices_and_valid_reasoning_usage() {
    for value in [
        serde_json::json!({ "choices": [{ "delta": {}, "finish_reason": "max_tokens" }] }),
        serde_json::json!({ "choices": [{ "finish_reason": "max_tokens" }], "usage": {
            "completion_tokens": 16, "completion_tokens_details": { "reasoning_tokens": 0 },
        } }),
        serde_json::json!({ "choices": [{ "finish_reason": "max_tokens" }], "usage": {
            "completion_tokens": -1, "completion_tokens_details": { "reasoning_tokens": 16 },
        } }),
        serde_json::json!({ "choices": [{ "finish_reason": "content_filter" }], "usage": {
            "completion_tokens": 16, "completion_tokens_details": { "reasoning_tokens": 16 },
        } }),
        serde_json::json!({ "choices": [], "usage": {
            "completion_tokens": 16, "completion_tokens_details": { "reasoning_tokens": 16 },
        } }),
    ] {
        let body = format!("data: {value}\n\ndata: [DONE]\n\n");
        assert!(!provider_health_stream_has_budget_exhausted("openai-chat", body.as_bytes()));
    }
}

#[tokio::test]
async fn core_health_probe_does_not_hide_errors_after_budget_exhaustion() {
    let initial = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"completion_tokens\":3,\"completion_tokens_details\":{\"reasoning_tokens\":13}}}\n\n";
    let (port, server) = mock_core_response("200 OK", "text/event-stream", initial,
        "data: {\"error\":{\"message\":\"upstream failed\"}}\n\n").await;
    let error = probe_core_model(&probe_config(port), "test-model", Some(2_000)).await.err().unwrap();
    assert!(error.contains("upstream failed"));
    server.await.unwrap();
}

#[tokio::test]
async fn core_health_probe_rejects_connection_failure() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let error = probe_core_model(&probe_config(port), "test-model", Some(2_000)).await.err().unwrap();
    assert!(error.contains("Health check request failed"));
}

#[tokio::test]
async fn core_health_probe_reports_timeout_reason_on_stalled_response() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 2048];
        let _ = socket.read(&mut buf).await;
        tokio::time::sleep(Duration::from_secs(3)).await;
    });
    let error = probe_core_model(&probe_config(port), "slow-model", Some(1_000))
        .await
        .err()
        .unwrap();
    server.abort();
    assert!(error.contains("Health check request failed"), "unexpected error: {error}");
    let lower = error.to_ascii_lowercase();
    assert!(
        lower.contains("timed out") || lower.contains("timeout"),
        "timeout error should preserve timeout cause: {error}"
    );
}

#[test]
fn bench_sse_scanner_vs_full_rescan_speedup() {
    let mut chunks: Vec<Vec<u8>> = (0..200)
        .map(|i| {
            format!(
                "data: {{\"id\":\"chatcmpl-{i}\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":null}}]}}\n\n"
            )
            .into_bytes()
        })
        .collect();
    chunks.push(
        b"data: {\"id\":\"chatcmpl-final\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"},\"finish_reason\":null}]}\n\n"
            .to_vec(),
    );

    const RUNS: usize = 4;
    let naive_start = Instant::now();
    for _ in 0..RUNS {
        let mut buf = Vec::new();
        let mut found = false;
        for chunk in &chunks {
            buf.extend_from_slice(chunk);
            if provider_health_stream_has_text("openai-chat", &buf) {
                found = true;
                break;
            }
        }
        assert!(found);
    }
    let naive = naive_start.elapsed();

    let streaming_start = Instant::now();
    for _ in 0..RUNS {
        let mut scanner = SseStreamScanner::new("openai-chat");
        let mut found = false;
        for chunk in &chunks {
            scanner.push(chunk).unwrap();
            if scanner.state.has_text {
                found = true;
                break;
            }
        }
        assert!(found);
    }
    let streaming = streaming_start.elapsed();
    let speedup = naive.as_secs_f64() / streaming.as_secs_f64().max(1e-9);
    eprintln!(
        "[bench] SSE scanner ({RUNS}x{} chunks): naive_O(C^2)={naive:?}, SseStreamScanner_O(C)={streaming:?}, speedup={speedup:.1}x",
        chunks.len()
    );
    assert!(
        speedup > 10.0,
        "Expected SseStreamScanner >10x speedup over O(C^2) full rescan, got {speedup:.1}x"
    );
}

#[tokio::test]
async fn health_probe_times_out_when_stream_stalls_after_headers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buf = [0u8; 2048];
        let _ = socket.read(&mut buf).await;
        let _ = socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });

    let started = Instant::now();
    let error = probe_core_model(&probe_config(port), "stalled-stream", Some(1_000))
        .await
        .err()
        .unwrap();
    server.abort();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "stalled SSE stream should time out promptly, took {:?}",
        started.elapsed()
    );
    let lower = error.to_ascii_lowercase();
    assert!(
        lower.contains("timed out") || lower.contains("timeout"),
        "expected timeout error, got: {error}"
    );
}

#[tokio::test]
async fn health_probe_cancels_in_flight_stalled_stream_and_releases_slot() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (accepted_tx, mut accepted_rx) = tokio::sync::mpsc::channel::<()>(4);
    let server = tokio::spawn(async move {
        let mut sockets = Vec::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let tx = accepted_tx.clone();
            sockets.push(tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let _ = socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
                    .await;
                let _ = tx.send(()).await;
                tokio::time::sleep(Duration::from_secs(30)).await;
            }));
        }
    });

    let group = format!("test-cancel-group-{}", std::process::id());
    let cfg = probe_config(port);
    let mut handles = Vec::new();
    for i in 0..2 {
        let cfg = cfg.clone();
        let group = group.clone();
        handles.push(tokio::spawn(async move {
            probe_core_model_with_group(&cfg, &format!("stalled-{i}"), Some(15_000), Some(group))
                .await
        }));
    }
    for _ in 0..2 {
        tokio::time::timeout(Duration::from_secs(3), accepted_rx.recv())
            .await
            .expect("stalled probe did not connect in time")
            .unwrap();
    }

    let cancel_start = Instant::now();
    cancel_health_probes(group.clone()).unwrap();
    for handle in handles {
        let err = tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .expect("cancelled probe did not exit promptly")
            .unwrap()
            .err()
            .unwrap();
        assert!(err.contains("cancelled"), "unexpected error: {err}");
    }
    assert!(
        cancel_start.elapsed() < Duration::from_secs(2),
        "cancellation took too long: {:?}",
        cancel_start.elapsed()
    );
    server.abort();

    // Verify slots were released and a follow-up probe succeeds immediately.
    let (ok_port, ok_server) = mock_core_response(
        "200 OK",
        "text/event-stream",
        "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n",
        "",
    )
    .await;
    let res = tokio::time::timeout(
        Duration::from_secs(2),
        probe_core_model(&probe_config(ok_port), "recovered-model", Some(2_000)),
    )
    .await
    .expect("follow-up probe blocked on semaphore")
    .unwrap();
    assert!(res.first_token_latency_ms.is_some());
    ok_server.await.unwrap();
}

#[tokio::test]
async fn health_probe_truncates_large_html_error_body() {
    let huge_html = format!(
        "<!DOCTYPE html>\n<html>\n<body>\n{}\n</body>\n</html>",
        "Bad Gateway ".repeat(3_000)
    );
    let (port, server) = mock_core_response("502 Bad Gateway", "text/html", &huge_html, "").await;
    let error = probe_core_model(&probe_config(port), "broken-upstream", Some(2_000))
        .await
        .err()
        .unwrap();
    let _ = server.await;
    assert!(error.starts_with("Upstream returned HTTP 502: <!DOCTYPE html>"));
    assert!(
        error.chars().count() <= 300,
        "error snippet should be bounded, got {} chars",
        error.chars().count()
    );
    assert!(!error.contains('\n'), "error snippet should collapse newlines");
}

#[tokio::test]
async fn health_probe_persists_usage_asynchronously_without_blocking_probe_return() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    struct SlowUsageHooks {
        persisted: Arc<AtomicBool>,
    }

    impl ecpa_core::runtime::UsageHooks for SlowUsageHooks {
        fn persist_local_usage_event(
            &self,
            _app: &ecpa_core::runtime::AppHandle,
            _source: &str,
            _event: serde_json::Value,
        ) -> Result<(), String> {
            std::thread::sleep(Duration::from_millis(450));
            self.persisted.store(true, Ordering::Release);
            Ok(())
        }
    }

    struct DummyHost;
    impl ecpa_core::runtime::HostPlatform for DummyHost {
        fn capabilities(&self) -> ecpa_core::runtime::RuntimeCapabilities {
            ecpa_core::runtime::RuntimeCapabilities::webui(String::new())
        }
        fn exit(&self, _code: i32) {}
        fn request_restart(&self) {}
        fn app_data_dir(&self) -> Result<std::path::PathBuf, String> {
            Err("unused".into())
        }
        fn is_ui_active(&self) -> bool {
            false
        }
    }

    let persisted = Arc::new(AtomicBool::new(false));
    let app = ecpa_core::runtime::AppHandle::new(Arc::new(DummyHost));
    app.manage(ecpa_core::runtime::RegisteredUsageHooks(Arc::new(SlowUsageHooks {
        persisted: Arc::clone(&persisted),
    })));

    let (port, server) = mock_core_response(
        "200 OK",
        "text/event-stream",
        "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n",
        "",
    )
    .await;
    let request = ProviderHealthProbeRequest {
        url: format!("http://127.0.0.1:{port}/v1/chat/completions"),
        header: HashMap::from([("Content-Type".to_string(), "application/json".to_string())]),
        data: "{}".to_string(),
        protocol: "openai-chat".to_string(),
        source_provider: None,
        proxy_url: None,
        timeout_ms: Some(2_000),
        model: "fast-model".to_string(),
        source: String::new(),
        auth_index: String::new(),
        probe_group: None,
    };
    let client = reqwest::Client::builder().build().unwrap();
    let res = execute_health_probe(Some(&app), client, request).await.unwrap();
    server.await.unwrap();
    assert!(res.first_token_latency_ms.is_some());
    assert!(
        res.response_latency_ms < 250,
        "probe latency should exclude slow SQLite persistence, got {}ms",
        res.response_latency_ms
    );
    assert!(
        !persisted.load(Ordering::Acquire),
        "probe should return before the 450ms background usage persistence completes"
    );

    let wait_deadline = Instant::now() + Duration::from_secs(3);
    while !persisted.load(Ordering::Acquire) && Instant::now() < wait_deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        persisted.load(Ordering::Acquire),
        "background usage writer should still persist the record"
    );
}
