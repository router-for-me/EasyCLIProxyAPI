use super::*;
use crate::core_config::{
    core_tls_settings_from_value, lock_core_config_file, read_core_config_document_at,
    read_core_config_meta_at,
};
use flate2::{write::GzEncoder, Compression};
use std::{io::Write, time::Instant};

fn sample_cfg(
    default_prompt: Option<(&str, PromptRewriteMode, bool)>,
    model_rules: &[(&str, &str, PromptRewriteMode, bool)],
) -> SavedClientPromptConfig {
    let models = model_rules
        .iter()
        .map(|&(id, p, mode, preserve)| (id.to_string(), AgentSystemPromptRule { prompt: p.to_string(), mode, preserve_dynamic_context: preserve }))
        .collect();
    SavedClientPromptConfig {
        port: None,
        default_rule: default_prompt.map(|(p, mode, preserve)| AgentSystemPromptRule { prompt: p.to_string(), mode, preserve_dynamic_context: preserve }),
        models,
        observed_default_prompt: None,
        overrides_enabled: None,
    }
}

fn rewrite_json(
    client: &str, kind: InferenceWireKind, path: &str, cfg: &SavedClientPromptConfig, body: Value,
) -> Option<(Value, Option<String>)> {
    let raw = serde_json::to_vec(&body).unwrap();
    let (rewritten, observed) = rewrite_inference_body_with_config(client, kind, path, cfg, &raw)?;
    Some((serde_json::from_slice(&rewritten).unwrap(), observed))
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("ecpa-prompts-{label}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

async fn spawn_echo_upstream() -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { break; };
            let _ = stream.set_nodelay(true);
            tokio::spawn(async move {
                let svc = hyper::service::service_fn(|req: Request<Incoming>| async move {
                    let bytes = req.into_body().collect().await.unwrap().to_bytes();
                    Ok::<_, Infallible>(Response::new(Full::new(bytes)))
                });
                let _ = hyper::server::conn::http1::Builder::new().keep_alive(true).serve_connection(TokioIo::new(stream), svc).await;
            });
        }
    });
    (port, task)
}

#[test]
fn rewrites_zcode_three_block_anthropic_system_and_preserves_dynamic_context() {
    let cfg = sample_cfg(Some(("Custom ZCode System Prompt", PromptRewriteMode::Replace, true)), &[]);
    let (parsed, observed) = rewrite_json("zcode", InferenceWireKind::AnthropicMessages, "/v1/messages", &cfg, json!({
        "model": "glm-5.3", "max_tokens": 16384, "tools": [{"name": "Bash"}, {"name": "Read"}],
        "system": [
            { "type": "text", "text": "You are ZCode, an interactive agent" },
            { "type": "text", "text": "You are an agent working with the user.\n# Harness", "cache_control": { "type": "ephemeral" } },
            { "type": "text", "text": "# Memory\nPersistent memory at ~/.zcode\n\n# Environment\ncwd: /repo", "cache_control": { "type": "ephemeral" } }
        ],
        "messages": [{ "role": "user", "content": "hello" }]
    })).unwrap();
    assert!(observed.unwrap().contains("You are ZCode, an interactive agent"));
    let sys = parsed["system"].as_array().unwrap();
    assert_eq!(sys.len(), 2);
    assert_eq!(sys[0]["text"], "Custom ZCode System Prompt");
    assert_eq!(sys[0]["cache_control"]["type"], "ephemeral");
    assert!(sys[1]["text"].as_str().unwrap().starts_with("# Memory\n"));
}

#[test]
fn skips_internal_utility_and_title_requests() {
    let cfg = sample_cfg(Some(("Custom Prompt", PromptRewriteMode::Replace, true)), &[]);
    assert!(rewrite_json("zcode", InferenceWireKind::AnthropicMessages, "/v1/messages", &cfg, json!({
        "model": "glm-5.3", "max_tokens": 4096, "tools": [{"name": "web_search"}],
        "system": "You are an assistant for performing a web search tool use.",
        "messages": [{ "role": "user", "content": "query" }]
    })).is_none());
    assert!(rewrite_json("zcode", InferenceWireKind::AnthropicMessages, "/v1/messages", &cfg, json!({
        "model": "glm-5.3", "max_tokens": 64, "system": "Name this chat",
        "messages": [{ "role": "user", "content": "hi" }]
    })).is_none());
}

#[test]
fn short_user_conversation_keeps_custom_prompt() {
    let cfg = sample_cfg(Some(("Custom Prompt", PromptRewriteMode::Replace, true)), &[]);
    let (parsed, _) = rewrite_json("zcode", InferenceWireKind::AnthropicMessages, "/v1/messages", &cfg, json!({
        "model": "glm-5.3", "max_tokens": 64,
        "system": [{ "type": "text", "text": "You are ZCode, an interactive agent" }],
        "messages": [{ "role": "user", "content": "hi" }]
    })).expect("a short chat turn must still be rewritten");
    assert_eq!(parsed["system"][0]["text"], "Custom Prompt");
}

#[test]
fn skips_responses_instruction_helpers() {
    let cfg = sample_cfg(Some(("Custom Prompt", PromptRewriteMode::Replace, true)), &[]);
    assert!(rewrite_json("opencode", InferenceWireKind::OpenAiResponses, "/v1/responses", &cfg, json!({
        "model": "glm-5.3", "max_output_tokens": 64, "instructions": "Name this chat",
        "input": [{ "role": "user", "content": "hi" }]
    })).is_none());
}

#[test]
fn anthropic_array_system_without_cache_control_stays_unmarked() {
    let cfg = sample_cfg(Some(("Custom Prompt", PromptRewriteMode::Replace, false)), &[]);
    let (parsed, _) = rewrite_json("zcode", InferenceWireKind::AnthropicMessages, "/v1/messages", &cfg, json!({
        "model": "glm-5.3", "system": [{ "type": "text", "text": "You are ZCode, an interactive agent" }],
        "messages": [{ "role": "user", "content": "hello there" }]
    })).unwrap();
    assert!(parsed["system"][0].get("cache_control").is_none());
}

#[test]
fn model_specific_rule_overrides_default_and_strips_cpa_prefixes() {
    let cfg = sample_cfg(
        Some(("Agent Default Prompt", PromptRewriteMode::Replace, true)),
        &[("deepseek-v4", "DeepSeek V4 Custom Prompt", PromptRewriteMode::Append, true)],
    );
    let (parsed, observed) = rewrite_json("opencode", InferenceWireKind::OpenAiChatCompletions, "/v1/chat/completions", &cfg, json!({
        "model": "cpa-gui/deepseek-v4", "tools": [{"name": "read"}, {"name": "edit"}],
        "messages": [
            { "role": "system", "content": "Original OpenCode Prompt\n\n<env>\ncwd=/tmp\n</env>" },
            { "role": "user", "content": "test" }
        ]
    })).unwrap();
    assert_eq!(observed.as_deref(), Some("Original OpenCode Prompt"));
    assert_eq!(parsed["messages"][0]["content"], "Original OpenCode Prompt\n\nDeepSeek V4 Custom Prompt\n\n<env>\ncwd=/tmp\n</env>");
}

#[test]
fn rewrites_responses_and_gemini_system_instructions() {
    let cfg = sample_cfg(Some(("Replaced Prompt", PromptRewriteMode::Replace, false)), &[]);
    let (resp_json, obs_resp) = rewrite_json("pi", InferenceWireKind::OpenAiResponses, "/v1/responses", &cfg, json!({
        "model": "gpt-5.4", "tools": [{"name": "bash"}], "instructions": "Original Pi Prompt",
        "input": [{"role": "user", "content": "hi"}]
    })).unwrap();
    assert_eq!(obs_resp.as_deref(), Some("Original Pi Prompt"));
    assert_eq!(resp_json["instructions"], "Replaced Prompt");

    let (gem_json, obs_gem) = rewrite_json(
        "antigravity-cli", InferenceWireKind::GeminiGenerateContent,
        "/v1beta/models/gemini-3.1-pro:streamGenerateContent", &cfg,
        json!({
            "systemInstruction": { "parts": [{ "text": "Original Antigravity Prompt\n\n<env>\ncwd=/app\n</env>" }] },
            "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }]
        }),
    ).unwrap();
    assert_eq!(obs_gem.as_deref(), Some("Original Antigravity Prompt"));
    assert_eq!(gem_json["systemInstruction"]["parts"][0]["text"], "Replaced Prompt");
}

#[test]
fn claude_switch_preserves_legacy_rules_and_round_trips_explicit_pause() {
    let legacy = r#"{"defaultRule":{"prompt":"Default","mode":"append"},"models":{"one":{"prompt":"Model","mode":"prepend","preserveDynamicContext":false}}}"#;
    for client in ["claude-code", "claude-desktop"] {
        let mut cfg: SavedClientPromptConfig = serde_json::from_str(legacy).unwrap();
        assert!(cfg.has_active_rules());
        assert!(!SavedClientPromptConfig::default().has_active_rules());
        let original = cfg.clone();
        cfg.overrides_enabled = Some(false);
        let mut restored: SavedClientPromptConfig = serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        restored.normalize_for_client(client);
        assert!(restored.has_saved_rules() && !restored.has_active_rules());
        assert!(restored.resolve_rule(Some("one")).is_none() && restored.resolve_rule(Some("other")).is_none());
        assert_eq!((&restored.default_rule, &restored.models), (&original.default_rule, &original.models));
        restored.overrides_enabled = Some(true);
        assert!(restored.has_active_rules());
        assert_eq!(restored.resolve_rule(Some("one")), original.resolve_rule(Some("one")));
        assert_eq!(restored.resolve_rule(Some("other")), original.resolve_rule(Some("other")));
    }
    let mut other: SavedClientPromptConfig = serde_json::from_str(legacy).unwrap();
    other.overrides_enabled = Some(false);
    other.normalize_for_client("zcode");
    assert!(other.has_active_rules());
}

#[tokio::test]
async fn paused_claude_proxy_forwards_original_bytes_and_resumes_each_mode() {
    let (upstream_port, echo) = spawn_echo_upstream().await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let payload = "{ \"model\": \"one\", \"system\": \"Original\", \"messages\": [] }";
    for client in ["claude-code", "claude-desktop"] {
        let (port, listener) = spawn_listener_for_client(client, 0, Some(upstream_port), None).await.unwrap();
        let req = || http.post(format!("http://127.0.0.1:{port}/v1/messages")).header("content-type", "application/json").body(payload);
        for (mode, expected) in [
            (PromptRewriteMode::Replace, "Model"),
            (PromptRewriteMode::Prepend, "Model\n\nOriginal"),
            (PromptRewriteMode::Append, "Original\n\nModel"),
        ] {
            let mut cfg = sample_cfg(Some(("Default", mode, false)), &[("one", "Model", mode, false)]);
            cfg.overrides_enabled = Some(false);
            PROMPT_STATE.lock().unwrap().clients.insert(client.to_string(), Arc::new(cfg));
            let original = req().send().await.unwrap().error_for_status().unwrap().bytes().await.unwrap();
            assert_eq!(original.as_ref(), payload.as_bytes());
            Arc::make_mut(PROMPT_STATE.lock().unwrap().clients.get_mut(client).unwrap()).overrides_enabled = Some(true);
            let rewritten: Value = req().send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
            assert_eq!(rewritten["system"], expected);
        }
        listener.stop();
        PROMPT_STATE.lock().unwrap().clients.remove(client);
    }
    echo.abort();
}

#[tokio::test]
async fn loopback_proxy_decompresses_gzip_rewrites_prompt_and_streams_sse() {
    let upstream_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let (captured_tx, captured_rx) = oneshot::channel::<Value>();
    let captured_tx = Arc::new(Mutex::new(Some(captured_tx)));
    tokio::spawn(async move {
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let svc = hyper::service::service_fn(move |req: Request<Incoming>| {
            let tx = captured_tx.clone();
            async move {
                let bytes = req.into_body().collect().await.unwrap().to_bytes();
                if let Some(sender) = tx.lock().unwrap().take() { let _ = sender.send(serde_json::from_slice(&bytes).unwrap()); }
                let sse = "event: message_start\ndata: {\"type\":\"message_start\"}\n\n";
                Ok::<_, Infallible>(Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, "text/event-stream")
                    .body(Full::new(Bytes::from(sse))).unwrap())
            }
        });
        let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
    });

    PROMPT_STATE.lock().unwrap().clients.insert(
        "zcode-test-isolated".to_string(),
        Arc::new(sample_cfg(Some(("Proxy Injected System Prompt", PromptRewriteMode::Replace, true)), &[])),
    );
    let (proxy_port, running) = spawn_listener_for_client("zcode-test-isolated", 0, Some(upstream_port), None).await.unwrap();
    let payload = serde_json::to_vec(&json!({
        "model": "glm-5.3", "max_tokens": 4096, "tools": [{"name": "Bash"}, {"name": "Read"}],
        "system": "Original ZCode System", "messages": [{"role": "user", "content": "ping"}]
    })).unwrap();
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&payload).unwrap();
    let resp = reqwest::Client::builder().no_proxy().build().unwrap()
        .post(format!("http://127.0.0.1:{proxy_port}/v1/messages"))
        .header("content-type", "application/json").header("content-encoding", "gzip")
        .body(gz.finish().unwrap()).send().await.unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert!(resp.text().await.unwrap().contains("message_start"));
    assert_eq!(captured_rx.await.unwrap()["system"], "Proxy Injected System Prompt");
    running.stop();
    let mut guard = PROMPT_STATE.lock().unwrap();
    guard.clients.remove("zcode-test-isolated");
    guard.active_ports.remove("zcode-test-isolated");
}

#[test]
fn maybe_gunzip_is_zero_copy_for_plain_and_decompresses_gzip() {
    let raw = b"{\"system\":\"plain\"}";
    let plain = maybe_gunzip(raw, &hyper::HeaderMap::new()).unwrap();
    assert!(matches!(plain, Cow::Borrowed(slice) if std::ptr::eq(slice.as_ptr(), raw.as_ptr())));
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(raw).unwrap();
    let mut headers = hyper::HeaderMap::new();
    headers.insert(CONTENT_ENCODING, hyper::header::HeaderValue::from_static("gzip"));
    let compressed = gz.finish().unwrap();
    let decoded = maybe_gunzip(&compressed, &headers).unwrap();
    assert!(matches!(decoded, Cow::Owned(_)));
    assert_eq!(decoded.as_ref(), raw);
}

#[test]
fn caches_upstream_target_and_zcode_prompt_and_invalidates_on_change() {
    let dir = unique_temp_dir("caches");
    let cfg_path = dir.join("config.yaml");
    let cert_path = dir.join("cert.pem");
    fs::write(&cert_path, b"cert-v1").unwrap();
    fs::write(&cfg_path, "config-version: 8\nserver:\n  port: 8317\n  tls:\n    enable: true\n    cert: cert.pem\n    key: key.pem\n").unwrap();

    let meta1 = read_core_config_meta_at(&cfg_path).unwrap();
    let t1 = resolve_upstream_core_target_with_meta(None, Some(&dir), Some(meta1.clone())).unwrap();
    let t2 = resolve_upstream_core_target_with_meta(None, Some(&dir), Some(meta1)).unwrap();
    assert!(Arc::ptr_eq(&t1, &t2) && t1.tls_enabled && t1.port == 8317);

    // Updating the TLS cert file invalidates the cached UpstreamTarget automatically.
    fs::write(&cert_path, b"cert-v2-updated").unwrap();
    let meta2 = read_core_config_meta_at(&cfg_path).unwrap();
    let t3 = resolve_upstream_core_target_with_meta(None, Some(&dir), Some(meta2)).unwrap();
    assert!(!Arc::ptr_eq(&t1, &t3));

    // Updating config.yaml port invalidates both CoreConfigMeta and UpstreamTarget.
    fs::write(&cfg_path, "config-version: 8\nserver:\n  port: 9317\n  tls:\n    enable: false\n").unwrap();
    let meta3 = read_core_config_meta_at(&cfg_path).unwrap();
    let t4 = resolve_upstream_core_target_with_meta(None, Some(&dir), Some(meta3)).unwrap();
    assert!(!Arc::ptr_eq(&t3, &t4) && !t4.tls_enabled && t4.port == 9317);

    // ZCode installed prompt extraction caches by (exe, file_stamp) and invalidates on write.
    let exe = dir.join("zcode");
    let bundle = dir.join("zcode.cjs");
    fs::write(&bundle, r#"var sJa="You are ZCode, an interactive agent",aJa="Identity V1",eWo="Sec";"#).unwrap();
    let p1 = try_extract_zcode_installed_prompt_at(&exe, &bundle).unwrap();
    assert!(p1.contains("Identity V1") && try_extract_zcode_installed_prompt_at(&exe, &bundle).as_deref() == Some(p1.as_str()));
    fs::write(&bundle, r#"var sJa="You are ZCode, an interactive agent",aJa="Identity V2 updated",eWo="Sec";"#).unwrap();
    assert!(try_extract_zcode_installed_prompt_at(&exe, &bundle).unwrap().contains("Identity V2 updated"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn table_driven_origin_sync_rewrites_json_and_text_formats() {
    let (old, new) = ("http://127.0.0.1:8317", "http://127.0.0.1:18320");
    let mut claude = vec![(PathBuf::from("settings.json"), Some(br#"{"env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:8317"}}"#.to_vec()))];
    assert!(apply_origin_sync_strategy(origin_sync_strategy(AgentClient::ClaudeCode).unwrap(), &mut claude, old, new).unwrap());
    assert!(String::from_utf8(claude[0].1.clone().unwrap()).unwrap().contains(new));

    let mut hermes = vec![(PathBuf::from("config.yaml"), Some(b"base_url: http://127.0.0.1:8317\n".to_vec()))];
    assert!(apply_origin_sync_strategy(origin_sync_strategy(AgentClient::Hermes).unwrap(), &mut hermes, old, new).unwrap());
    assert_eq!(String::from_utf8(hermes[0].1.clone().unwrap()).unwrap(), format!("base_url: {new}\n"));

    let mut kimi = vec![(PathBuf::from("config.toml"), Some(b"base_url = \"http://127.0.0.1:8317\"\n".to_vec()))];
    assert!(!apply_origin_sync_strategy(origin_sync_strategy(AgentClient::KimiCode).unwrap(), &mut kimi, old, new).unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bench_prompt_proxy_cached_pooled_speedup() {
    let dir = unique_temp_dir("bench-proxy");
    let config_path = dir.join("config.yaml");
    let (upstream_port, echo) = spawn_echo_upstream().await;
    let mut yaml = format!("config-version: 8\nserver:\n  host: 127.0.0.1\n  port: {upstream_port}\n  tls:\n    enable: false\nrouting:\n  strategy: round-robin\napi-keys:\n  openai-compatibility:\n");
    for i in 0..30 {
        yaml.push_str(&format!("    - name: p-{i}\n      base-url: https://api{i}.example.com/v1\n      keys:\n        - api-key: sk-{i}\n      models:\n        - name: m-{i}\n"));
    }
    fs::write(&config_path, &yaml).unwrap();

    let big_prompt = "P".repeat(16 * 1024);
    let cfg = SavedClientPromptConfig {
        default_rule: Some(AgentSystemPromptRule { prompt: "Bench Prompt".into(), mode: PromptRewriteMode::Replace, preserve_dynamic_context: false }),
        models: (0..10).map(|i| (format!("model-{i}"), AgentSystemPromptRule { prompt: big_prompt.clone(), mode: PromptRewriteMode::Replace, preserve_dynamic_context: false })).collect(),
        observed_default_prompt: Some("Original".into()),
        ..Default::default()
    };
    PROMPT_STATE.lock().unwrap().clients.insert("bench-proxy".to_string(), Arc::new(cfg));

    // Exact pre-P1 uncached/unpooled resolver: global lock + YAML disk parse + fresh TLS/Hyper client.
    let resolve_uncached = |path: &Path| -> UpstreamTarget {
        let _guard = lock_core_config_file().unwrap();
        let (_, doc) = read_core_config_document_at(path).unwrap();
        let tls = core_tls_settings_from_value(&doc).unwrap();
        let port = doc.get("server").and_then(|s| s.get("port")).and_then(|v| v.as_u64()).unwrap_or(8317) as u16;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let tls_cfg = rustls::ClientConfig::builder().with_root_certificates(rustls::RootCertStore::empty()).with_no_client_auth();
        let connector = hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls_cfg).https_or_http().enable_http1().build();
        UpstreamTarget { client: Client::builder(TokioExecutor::new()).build(connector), tls_enabled: tls.enabled, port }
    };

    const WORKERS: usize = 16;
    const ROUNDS: usize = 5;
    const TOTAL: usize = WORKERS * ROUNDS;

    let res_uncached = {
        let start = Instant::now();
        let tasks: Vec<_> = (0..TOTAL).map(|_| {
            let p = config_path.clone();
            tokio::spawn(async move { assert_eq!(resolve_uncached(&p).port, upstream_port); })
        }).collect();
        for t in tasks { t.await.unwrap(); }
        start.elapsed()
    };
    let _ = resolve_upstream_core_target_with_meta(None, Some(&dir), read_core_config_meta_at(&config_path).ok()).unwrap();
    let res_cached = {
        let start = Instant::now();
        let tasks: Vec<_> = (0..TOTAL).map(|_| {
            let (p, d) = (config_path.clone(), dir.clone());
            tokio::spawn(async move {
                assert_eq!(resolve_upstream_core_target_with_meta(None, Some(&d), read_core_config_meta_at(&p).ok()).unwrap().port, upstream_port);
            })
        }).collect();
        for t in tasks { t.await.unwrap(); }
        start.elapsed()
    };
    let res_speedup = res_uncached.as_secs_f64() / res_cached.as_secs_f64().max(1e-9);

    let spawn_bench_proxy = |use_cache: bool| {
        let (cfg_path, install_dir) = (config_path.clone(), dir.clone());
        async move {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let task = tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else { break; };
                    let _ = stream.set_nodelay(true);
                    let (cp, idir) = (cfg_path.clone(), install_dir.clone());
                    tokio::spawn(async move {
                        let svc = hyper::service::service_fn(move |req: Request<Incoming>| {
                            let (cp, idir) = (cp.clone(), idir.clone());
                            async move {
                                let target = if use_cache {
                                    resolve_upstream_core_target_with_meta(None, Some(&idir), read_core_config_meta_at(&cp).ok()).unwrap()
                                } else {
                                    let _cloned = (*PROMPT_STATE.lock().unwrap().clients["bench-proxy"]).clone();
                                    Arc::new(resolve_uncached(&cp))
                                };
                                forward_prompt_proxy_request("bench-proxy", req, None, &target).await
                            }
                        });
                        let _ = hyper::server::conn::http1::Builder::new().keep_alive(true).serve_connection(TokioIo::new(stream), svc).await;
                    });
                }
            });
            (port, task)
        }
    };

    let (uncached_port, uncached_srv) = spawn_bench_proxy(false).await;
    let (cached_port, cached_srv) = spawn_bench_proxy(true).await;
    let payload = Bytes::from(serde_json::to_vec(&json!({
        "model": "gpt-5", "system": "Original", "messages": [{"role": "user", "content": "hello world"}]
    })).unwrap());
    let http = reqwest::Client::builder().no_proxy().pool_max_idle_per_host(WORKERS).build().unwrap();

    let run_load = |port: u16, rounds: usize| {
        let (http, payload) = (http.clone(), payload.clone());
        async move {
            let start = Instant::now();
            let tasks: Vec<_> = (0..WORKERS).map(|_| {
                let (h, p) = (http.clone(), payload.clone());
                tokio::spawn(async move {
                    for _ in 0..rounds {
                        let resp: Value = h.post(format!("http://127.0.0.1:{port}/v1/messages"))
                            .header("content-type", "application/json").body(p.clone()).send().await.unwrap().json().await.unwrap();
                        assert_eq!(resp["system"], "Bench Prompt");
                    }
                })
            }).collect();
            for t in tasks { t.await.unwrap(); }
            start.elapsed()
        }
    };

    // Warm pooled connections once before timing steady-state concurrent proxy traffic.
    let _ = run_load(cached_port, 1).await;
    let proxy_uncached = run_load(uncached_port, ROUNDS).await;
    let proxy_cached = run_load(cached_port, ROUNDS).await;
    let proxy_speedup = proxy_uncached.as_secs_f64() / proxy_cached.as_secs_f64().max(1e-9);
    eprintln!(
        "[bench] Prompt proxy resolve ({TOTAL} concurrent): uncached={res_uncached:?}, cached={res_cached:?}, speedup={res_speedup:.1}x\n\
         [bench] Prompt proxy loopback roundtrip ({TOTAL} reqs, {WORKERS} concurrent): uncached={proxy_uncached:?}, cached={proxy_cached:?}, speedup={proxy_speedup:.1}x"
    );

    uncached_srv.abort();
    cached_srv.abort();
    echo.abort();
    PROMPT_STATE.lock().unwrap().clients.remove("bench-proxy");
    let _ = fs::remove_dir_all(&dir);
    assert!(res_speedup > 20.0, "Expected >20x resolve speedup, got {res_speedup:.1}x");
    assert!(proxy_speedup > 5.0, "Expected >5x loopback proxy speedup, got {proxy_speedup:.1}x");
}

#[test]
fn stepcode_is_registered_and_rewrites_prompt_while_preserving_dynamic_sections() {
    assert_eq!(normalize_prompt_client_id("stepcode").unwrap(), "stepcode");
    assert!(builtin_template_for_client("stepcode").contains("You are StepCode"));

    let raw_prompt = "\
You are StepCode, an interactive terminal coding agent developed by StepFun.

Available tools:
- read: Read files

Guidelines:
- Be concise in your responses

<project_context>

Project-specific instructions and guidelines:

<project_instructions path=\"D:/repo/AGENTS.md\">
Always run tests.
</project_instructions>

</project_context>

The following skills provide specialized instructions for specific tasks.
<available_skills>
  <skill><name>demo</name></skill>
</available_skills>

# StepCode operating contract
Use the structured tools exposed by the model API.
<env>
Working directory: D:/repo
Platform: win32
Today's date: 2026-12-06
Operating mode: all-tools
</env>
Inspect before mutating, preserve unrelated user changes, and use the runtime's approval result.
Current working directory: D:/repo";

    let body = serde_json::to_vec(&json!({
        "model": "step-5",
        "tools": [{"type": "function", "function": {"name": "read"}}],
        "messages": [
            { "role": "system", "content": raw_prompt },
            { "role": "user", "content": "fix bug" }
        ]
    }))
    .unwrap();

    let keep_cfg = sample_cfg(
        Some(("Custom StepCode Prompt", PromptRewriteMode::Replace, true)),
        &[],
    );
    let (rewritten, observed) = rewrite_inference_body_with_config(
        "stepcode",
        InferenceWireKind::OpenAiChatCompletions,
        "/v1/chat/completions",
        &keep_cfg,
        &body,
    )
    .unwrap();

    let obs = observed.unwrap();
    assert!(obs.contains("You are StepCode"));
    assert!(obs.contains("# StepCode operating contract"));
    assert!(obs.contains("Inspect before mutating"));
    assert!(!obs.contains("<project_context>"));
    assert!(!obs.contains("<available_skills>"));
    assert!(!obs.contains("Working directory: D:/repo"));
    assert!(!obs.contains("Current working directory: D:/repo"));

    let parsed: Value = serde_json::from_slice(&rewritten).unwrap();
    let content = parsed["messages"][0]["content"].as_str().unwrap();
    assert!(content.starts_with("Custom StepCode Prompt\n\n<project_context>"));
    assert!(content.contains("<available_skills>"));
    assert!(content.contains("<env>\nWorking directory: D:/repo"));
    assert!(content.ends_with("Current working directory: D:/repo"));
    assert!(!content.contains("# StepCode operating contract"));

    let drop_cfg = sample_cfg(
        Some(("Custom StepCode Prompt", PromptRewriteMode::Replace, false)),
        &[],
    );
    let (rewritten_drop, _) = rewrite_inference_body_with_config(
        "stepcode",
        InferenceWireKind::OpenAiChatCompletions,
        "/v1/chat/completions",
        &drop_cfg,
        &body,
    )
    .unwrap();
    let parsed_drop: Value = serde_json::from_slice(&rewritten_drop).unwrap();
    assert_eq!(
        parsed_drop["messages"][0]["content"],
        "Custom StepCode Prompt"
    );
}

#[test]
fn skips_stepcode_compaction_and_prompt_optimizer_helpers() {
    let cfg = sample_cfg(
        Some(("Custom StepCode Prompt", PromptRewriteMode::Replace, true)),
        &[],
    );
    for helper_prompt in [
        "You are a context summarization assistant. Your task is to read a conversation between a user and an AI coding assistant.",
        "You are a Prompt Engineering Expert specializing in improving user prompts for StepCode.",
        "Generate a concise title for this coding session.",
    ] {
        let body = serde_json::to_vec(&json!({
            "model": "step-5",
            "max_tokens": 512,
            "messages": [
                { "role": "system", "content": helper_prompt },
                { "role": "user", "content": "input" }
            ]
        }))
        .unwrap();
        assert!(rewrite_inference_body_with_config(
            "stepcode",
            InferenceWireKind::OpenAiChatCompletions,
            "/v1/chat/completions",
            &cfg,
            &body,
        )
        .is_none());
    }
}

#[test]
fn stepcode_handles_crlf_line_endings_and_inline_tag_mentions() {
    let crlf_prompt = [
        "You are StepCode, an interactive terminal coding agent developed by StepFun.",
        "",
        "<project_context>",
        "<project_instructions path=\"D:/repo/AGENTS.md\">",
        "Do not emit literal `</project_context>` or `<env>` markers inline.",
        "</project_instructions>",
        "</project_context>",
        "",
        "# StepCode operating contract",
        "Use the structured tools exposed by the model API.",
        "<env>",
        "Working directory: D:/repo",
        "Platform: win32",
        "</env>",
        "Inspect before mutating.",
        "Current working directory: D:/repo",
    ]
    .join("\r\n");

    let body = serde_json::to_vec(&json!({
        "model": "step-5",
        "tools": [{"type": "function", "function": {"name": "read"}}],
        "messages": [
            { "role": "system", "content": crlf_prompt },
            { "role": "user", "content": "check crlf" }
        ]
    }))
    .unwrap();

    let cfg = sample_cfg(
        Some(("Custom Prompt", PromptRewriteMode::Replace, true)),
        &[],
    );
    let (rewritten, observed) = rewrite_inference_body_with_config(
        "stepcode",
        InferenceWireKind::OpenAiChatCompletions,
        "/v1/chat/completions",
        &cfg,
        &body,
    )
    .unwrap();

    let obs = observed.unwrap();
    assert!(!obs.contains('\r'));
    assert!(obs.contains("# StepCode operating contract\nUse the structured tools"));
    assert!(obs.contains("Inspect before mutating."));
    assert!(!obs.contains("Working directory: D:/repo"));
    assert!(!obs.contains("<project_context>"));
    assert!(!obs.contains("Current working directory: D:/repo"));

    let parsed: Value = serde_json::from_slice(&rewritten).unwrap();
    let content = parsed["messages"][0]["content"].as_str().unwrap();
    assert!(!content.contains('\r'));
    assert!(content.contains("literal `</project_context>` or `<env>` markers inline."));
    assert!(content.contains("<env>\nWorking directory: D:/repo\nPlatform: win32\n</env>"));
    assert!(content.ends_with("Current working directory: D:/repo"));

    let generic_crlf = serde_json::to_vec(&json!({
        "model": "deepseek-v4",
        "tools": [{"name": "read"}],
        "messages": [
            { "role": "system", "content": "Original OpenCode Prompt\r\n\r\n<env>\r\ncwd=C:/repo\r\n</env>" },
            { "role": "user", "content": "hi" }
        ]
    }))
    .unwrap();
    let (gen_rewritten, gen_obs) = rewrite_inference_body_with_config(
        "opencode",
        InferenceWireKind::OpenAiChatCompletions,
        "/v1/chat/completions",
        &cfg,
        &generic_crlf,
    )
    .unwrap();
    assert_eq!(gen_obs.as_deref(), Some("Original OpenCode Prompt"));
    let gen_parsed: Value = serde_json::from_slice(&gen_rewritten).unwrap();
    assert_eq!(
        gen_parsed["messages"][0]["content"],
        "Custom Prompt\n\n<env>\ncwd=C:/repo\n</env>"
    );
}

#[test]
fn prepare_proxy_request_headers_strips_hop_by_hop_and_sets_buffered_length() {
    use hyper::header::{HeaderMap, HeaderName, HeaderValue};

    let mut headers = HeaderMap::new();
    headers.insert(HOST, HeaderValue::from_static("client.local:9999"));
    headers.insert(
        hyper::header::CONNECTION,
        HeaderValue::from_static("keep-alive, X-Hop-Secret"),
    );
    headers.insert(
        HeaderName::from_static("x-hop-secret"),
        HeaderValue::from_static("drop-me"),
    );
    headers.insert(
        HeaderName::from_static("proxy-connection"),
        HeaderValue::from_static("keep-alive"),
    );
    headers.insert(
        hyper::header::TRANSFER_ENCODING,
        HeaderValue::from_static("chunked"),
    );
    headers.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    headers.insert(
        HeaderName::from_static("x-keep"),
        HeaderValue::from_static("ok"),
    );

    // Buffered but unrewritten: strip TE and Connection-nominated headers, preserve Content-Encoding, set exact Content-Length.
    let unrewritten = prepare_proxy_request_headers(&headers, 8317, false, Some(42));
    assert_eq!(unrewritten.get(HOST).unwrap(), "127.0.0.1:8317");
    assert_eq!(unrewritten.get(CONTENT_LENGTH).unwrap(), "42");
    assert_eq!(unrewritten.get(CONTENT_ENCODING).unwrap(), "gzip");
    assert_eq!(unrewritten.get("x-keep").unwrap(), "ok");
    assert!(unrewritten.get(hyper::header::TRANSFER_ENCODING).is_none());
    assert!(unrewritten.get(hyper::header::CONNECTION).is_none());
    assert!(unrewritten.get("x-hop-secret").is_none());
    assert!(unrewritten.get("proxy-connection").is_none());

    // Rewritten after gunzip: also strip Content-Encoding and replace Content-Length.
    let rewritten = prepare_proxy_request_headers(&headers, 8317, true, Some(128));
    assert_eq!(rewritten.get(CONTENT_LENGTH).unwrap(), "128");
    assert!(rewritten.get(CONTENT_ENCODING).is_none());
    assert!(rewritten.get(hyper::header::TRANSFER_ENCODING).is_none());
    assert!(rewritten.get("x-hop-secret").is_none());

    // Streaming pass-through: strip TE and Connection-nominated headers, do not synthesize Content-Length.
    let streaming = prepare_proxy_request_headers(&headers, 8317, false, None);
    assert!(streaming.get(CONTENT_LENGTH).is_none());
    assert_eq!(streaming.get(CONTENT_ENCODING).unwrap(), "gzip");
    assert!(streaming.get(hyper::header::TRANSFER_ENCODING).is_none());
    assert!(streaming.get("x-hop-secret").is_none());
}

#[tokio::test]
async fn chunked_unrewritten_request_forwards_exact_content_length_and_strips_hop_headers() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let upstream_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let svc = hyper::service::service_fn(|req: Request<Incoming>| async move {
            let has_te = req.headers().contains_key(hyper::header::TRANSFER_ENCODING);
            let has_hop = req.headers().contains_key("x-hop-secret");
            let keep = req
                .headers()
                .get("x-keep")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let content_len = req
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let body = req.into_body().collect().await.unwrap().to_bytes();
            let summary = serde_json::to_vec(&json!({
                "has_te": has_te,
                "has_hop": has_hop,
                "keep": keep,
                "content_length": content_len,
                "body_len": body.len(),
            }))
            .unwrap();
            Ok::<_, Infallible>(
                Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Full::new(Bytes::from(summary)))
                    .unwrap(),
            )
        });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(stream), svc)
            .await;
    });

    let client_id = "test-chunked-unrewritten";
    PROMPT_STATE.lock().unwrap().clients.insert(
        client_id.into(),
        Arc::new(sample_cfg(
            Some(("Custom Prompt", PromptRewriteMode::Replace, true)),
            &[],
        )),
    );
    let _ = rustls::crypto::ring::default_provider().install_default();
    let tls_cfg = rustls::ClientConfig::builder()
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    let connector = hyper_rustls::HttpsConnectorBuilder::new()
        .with_tls_config(tls_cfg)
        .https_or_http()
        .enable_http1()
        .build();
    let target = Arc::new(UpstreamTarget {
        client: Client::builder(TokioExecutor::new()).build(connector),
        tls_enabled: false,
        port: upstream_port,
    });

    let proxy_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let proxy_port = proxy_listener.local_addr().unwrap().port();
    let proxy_target = Arc::clone(&target);
    let proxy_task = tokio::spawn(async move {
        let (stream, _) = proxy_listener.accept().await.unwrap();
        let svc = hyper::service::service_fn(move |req: Request<Incoming>| {
            let target = Arc::clone(&proxy_target);
            async move { forward_prompt_proxy_request(client_id, req, None, &target).await }
        });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(stream), svc)
            .await;
    });

    // Helper prompt triggers active_rewrite buffering, while rewrite returns None (pass-through).
    let payload = serde_json::to_vec(&json!({
        "model": "gpt-5",
        "messages": [
            { "role": "system", "content": "Generate a concise title for this coding session." },
            { "role": "user", "content": "hello" }
        ]
    }))
    .unwrap();
    let raw_req = format!(
        "POST /v1/chat/completions HTTP/1.1\r\n\
         Host: 127.0.0.1:{proxy_port}\r\n\
         Content-Type: application/json\r\n\
         Transfer-Encoding: chunked\r\n\
         Connection: close, X-Hop-Secret\r\n\
         X-Hop-Secret: secret\r\n\
         X-Keep: yes\r\n\
         \r\n\
         {:x}\r\n{}\r\n0\r\n\r\n",
        payload.len(),
        std::str::from_utf8(&payload).unwrap()
    );

    let mut conn = tokio::net::TcpStream::connect(("127.0.0.1", proxy_port))
        .await
        .unwrap();
    conn.write_all(raw_req.as_bytes()).await.unwrap();
    let mut raw_resp = String::new();
    conn.read_to_string(&mut raw_resp).await.unwrap();

    PROMPT_STATE.lock().unwrap().clients.remove(client_id);
    proxy_task.abort();
    upstream_task.abort();

    let (_, resp_body) = raw_resp
        .split_once("\r\n\r\n")
        .expect("HTTP response should contain header/body separator");
    assert!(raw_resp.starts_with("HTTP/1.1 200 OK"), "{raw_resp}");
    let parsed: Value = serde_json::from_str(resp_body).unwrap();
    assert_eq!(parsed["has_te"], false);
    assert_eq!(parsed["has_hop"], false);
    assert_eq!(parsed["keep"], "yes");
    assert_eq!(parsed["content_length"], payload.len().to_string());
    assert_eq!(parsed["body_len"], payload.len());
}
