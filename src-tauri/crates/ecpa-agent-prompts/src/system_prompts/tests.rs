use super::*;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;
use std::sync::Arc;

fn sample_cfg(
    default_prompt: Option<(&str, PromptRewriteMode, bool)>,
    model_rules: &[(&str, &str, PromptRewriteMode, bool)],
) -> SavedClientPromptConfig {
    let mut models = BTreeMap::new();
    for &(id, prompt, mode, preserve) in model_rules {
        models.insert(
            id.to_string(),
            AgentSystemPromptRule {
                prompt: prompt.to_string(),
                mode,
                preserve_dynamic_context: preserve,
            },
        );
    }
    SavedClientPromptConfig {
        port: None,
        default_rule: default_prompt.map(|(p, mode, preserve)| AgentSystemPromptRule {
            prompt: p.to_string(),
            mode,
            preserve_dynamic_context: preserve,
        }),
        models,
        observed_default_prompt: None,
        overrides_enabled: None,
    }
}

#[test]
fn rewrites_zcode_three_block_anthropic_system_and_preserves_dynamic_context() {
    let cfg = sample_cfg(
        Some((
            "Custom ZCode System Prompt",
            PromptRewriteMode::Replace,
            true,
        )),
        &[],
    );
    let body = serde_json::to_vec(&json!({
        "model": "glm-5.3",
        "max_tokens": 16384,
        "tools": [{"name": "Bash"}, {"name": "Read"}],
        "system": [
            { "type": "text", "text": "You are ZCode, an interactive agent" },
            { "type": "text", "text": "You are an agent working with the user.\n# Harness", "cache_control": { "type": "ephemeral" } },
            { "type": "text", "text": "# Memory\nPersistent memory at ~/.zcode\n\n# Environment\ncwd: /repo", "cache_control": { "type": "ephemeral" } }
        ],
        "messages": [{ "role": "user", "content": "hello" }]
    }))
    .unwrap();

    let (rewritten, observed) = rewrite_inference_body_with_config(
        "zcode",
        InferenceWireKind::AnthropicMessages,
        "/v1/messages",
        &cfg,
        &body,
    )
    .unwrap();

    assert!(observed
        .unwrap()
        .contains("You are ZCode, an interactive agent"));
    let parsed: Value = serde_json::from_slice(&rewritten).unwrap();
    let sys = parsed["system"].as_array().unwrap();
    assert_eq!(sys.len(), 2);
    assert_eq!(sys[0]["text"], "Custom ZCode System Prompt");
    assert_eq!(sys[0]["cache_control"]["type"], "ephemeral");
    assert!(sys[1]["text"].as_str().unwrap().starts_with("# Memory\n"));
}

#[test]
fn skips_internal_utility_and_title_requests() {
    let cfg = sample_cfg(
        Some(("Custom Prompt", PromptRewriteMode::Replace, true)),
        &[],
    );
    let web_helper = serde_json::to_vec(&json!({
        "model": "glm-5.3",
        "max_tokens": 4096,
        "tools": [{"name": "web_search"}],
        "system": "You are an assistant for performing a web search tool use.",
        "messages": [{ "role": "user", "content": "query" }]
    }))
    .unwrap();
    assert!(rewrite_inference_body_with_config(
        "zcode",
        InferenceWireKind::AnthropicMessages,
        "/v1/messages",
        &cfg,
        &web_helper,
    )
    .is_none());

    let title_call = serde_json::to_vec(&json!({
        "model": "glm-5.3",
        "max_tokens": 64,
        "system": "Name this chat",
        "messages": [{ "role": "user", "content": "hi" }]
    }))
    .unwrap();
    assert!(rewrite_inference_body_with_config(
        "zcode",
        InferenceWireKind::AnthropicMessages,
        "/v1/messages",
        &cfg,
        &title_call,
    )
    .is_none());
}

#[test]
fn short_user_conversation_keeps_custom_prompt() {
    let cfg = sample_cfg(
        Some(("Custom Prompt", PromptRewriteMode::Replace, true)),
        &[],
    );
    let body = serde_json::to_vec(&json!({
        "model": "glm-5.3",
        "max_tokens": 64,
        "system": [{ "type": "text", "text": "You are ZCode, an interactive agent" }],
        "messages": [{ "role": "user", "content": "hi" }]
    }))
    .unwrap();
    let (rewritten, _) = rewrite_inference_body_with_config(
        "zcode",
        InferenceWireKind::AnthropicMessages,
        "/v1/messages",
        &cfg,
        &body,
    )
    .expect("a short chat turn must still be rewritten");
    let parsed: Value = serde_json::from_slice(&rewritten).unwrap();
    assert_eq!(parsed["system"][0]["text"], "Custom Prompt");
}

#[test]
fn skips_responses_instruction_helpers() {
    let cfg = sample_cfg(
        Some(("Custom Prompt", PromptRewriteMode::Replace, true)),
        &[],
    );
    let helper = serde_json::to_vec(&json!({
        "model": "glm-5.3",
        "max_output_tokens": 64,
        "instructions": "Name this chat",
        "input": [{ "role": "user", "content": "hi" }]
    }))
    .unwrap();
    assert!(rewrite_inference_body_with_config(
        "opencode",
        InferenceWireKind::OpenAiResponses,
        "/v1/responses",
        &cfg,
        &helper,
    )
    .is_none());
}

#[test]
fn anthropic_array_system_without_cache_control_stays_unmarked() {
    let cfg = sample_cfg(
        Some(("Custom Prompt", PromptRewriteMode::Replace, false)),
        &[],
    );
    let body = serde_json::to_vec(&json!({
        "model": "glm-5.3",
        "system": [{ "type": "text", "text": "You are ZCode, an interactive agent" }],
        "messages": [{ "role": "user", "content": "hello there" }]
    }))
    .unwrap();
    let (rewritten, _) = rewrite_inference_body_with_config(
        "zcode",
        InferenceWireKind::AnthropicMessages,
        "/v1/messages",
        &cfg,
        &body,
    )
    .unwrap();
    let parsed: Value = serde_json::from_slice(&rewritten).unwrap();
    assert!(parsed["system"][0].get("cache_control").is_none());
}

#[test]
fn model_specific_rule_overrides_default_and_strips_cpa_prefixes() {
    let cfg = sample_cfg(
        Some(("Agent Default Prompt", PromptRewriteMode::Replace, true)),
        &[(
            "deepseek-v4",
            "DeepSeek V4 Custom Prompt",
            PromptRewriteMode::Append,
            true,
        )],
    );
    let body = serde_json::to_vec(&json!({
        "model": "cpa-gui/deepseek-v4",
        "tools": [{"name": "read"}, {"name": "edit"}],
        "messages": [
            { "role": "system", "content": "Original OpenCode Prompt\n\n<env>\ncwd=/tmp\n</env>" },
            { "role": "user", "content": "test" }
        ]
    }))
    .unwrap();

    let (rewritten, observed) = rewrite_inference_body_with_config(
        "opencode",
        InferenceWireKind::OpenAiChatCompletions,
        "/v1/chat/completions",
        &cfg,
        &body,
    )
    .unwrap();

    assert_eq!(observed.as_deref(), Some("Original OpenCode Prompt"));
    let parsed: Value = serde_json::from_slice(&rewritten).unwrap();
    let content = parsed["messages"][0]["content"].as_str().unwrap();
    assert_eq!(
        content,
        "Original OpenCode Prompt\n\nDeepSeek V4 Custom Prompt\n\n<env>\ncwd=/tmp\n</env>"
    );
}

#[test]
fn rewrites_responses_and_gemini_system_instructions() {
    let cfg = sample_cfg(
        Some(("Replaced Prompt", PromptRewriteMode::Replace, false)),
        &[],
    );

    let responses_body = serde_json::to_vec(&json!({
        "model": "gpt-5.4",
        "tools": [{"name": "bash"}],
        "instructions": "Original Pi Prompt",
        "input": [{"role": "user", "content": "hi"}]
    }))
    .unwrap();
    let (rewritten_resp, obs_resp) = rewrite_inference_body_with_config(
        "pi",
        InferenceWireKind::OpenAiResponses,
        "/v1/responses",
        &cfg,
        &responses_body,
    )
    .unwrap();
    assert_eq!(obs_resp.as_deref(), Some("Original Pi Prompt"));
    let resp_json: Value = serde_json::from_slice(&rewritten_resp).unwrap();
    assert_eq!(resp_json["instructions"], "Replaced Prompt");

    let gemini_body = serde_json::to_vec(&json!({
        "systemInstruction": {
            "parts": [{ "text": "Original Antigravity Prompt\n\n<env>\ncwd=/app\n</env>" }]
        },
        "contents": [{ "role": "user", "parts": [{ "text": "hi" }] }]
    }))
    .unwrap();
    let (rewritten_gem, obs_gem) = rewrite_inference_body_with_config(
        "antigravity-cli",
        InferenceWireKind::GeminiGenerateContent,
        "/v1beta/models/gemini-3.1-pro:streamGenerateContent",
        &cfg,
        &gemini_body,
    )
    .unwrap();
    assert_eq!(obs_gem.as_deref(), Some("Original Antigravity Prompt"));
    let gem_json: Value = serde_json::from_slice(&rewritten_gem).unwrap();
    assert_eq!(
        gem_json["systemInstruction"]["parts"][0]["text"],
        "Replaced Prompt"
    );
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
        let mut restored: SavedClientPromptConfig =
            serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        restored.normalize_for_client(client);
        assert!(restored.has_saved_rules());
        assert!(!restored.has_active_rules());
        assert!(restored.resolve_rule(Some("one")).is_none());
        assert!(restored.resolve_rule(Some("other")).is_none());
        assert_eq!(restored.default_rule, original.default_rule);
        assert_eq!(restored.models, original.models);
        restored.overrides_enabled = Some(true);
        assert!(restored.has_active_rules());
        assert_eq!(
            restored.resolve_rule(Some("one")),
            original.resolve_rule(Some("one"))
        );
        assert_eq!(
            restored.resolve_rule(Some("other")),
            original.resolve_rule(Some("other"))
        );
    }
    let mut other: SavedClientPromptConfig = serde_json::from_str(legacy).unwrap();
    other.overrides_enabled = Some(false);
    other.normalize_for_client("zcode");
    assert!(other.has_active_rules());
}

#[tokio::test]
async fn paused_claude_proxy_forwards_original_bytes_and_resumes_each_mode() {
    for client in ["claude-code", "claude-desktop"] {
        let upstream = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = upstream.local_addr().unwrap().port();
        let echo = tokio::spawn(async move {
            loop {
                let (stream, _) = upstream.accept().await.unwrap();
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(|req: Request<Incoming>| async move {
                        let bytes = req.into_body().collect().await.unwrap().to_bytes();
                        Ok::<_, Infallible>(Response::new(Full::new(bytes)))
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        });
        let (port, listener) = spawn_listener_for_client(client, 0, Some(port), None)
            .await
            .unwrap();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let payload = "{ \"model\": \"one\", \"system\": \"Original\", \"messages\": [] }";
        let request = || {
            http.post(format!("http://127.0.0.1:{port}/v1/messages"))
                .header("content-type", "application/json")
                .body(payload)
        };
        for (mode, expected) in [
            (PromptRewriteMode::Replace, "Model"),
            (PromptRewriteMode::Prepend, "Model\n\nOriginal"),
            (PromptRewriteMode::Append, "Original\n\nModel"),
        ] {
            let mut cfg = sample_cfg(
                Some(("Default", mode, false)),
                &[("one", "Model", mode, false)],
            );
            cfg.overrides_enabled = Some(false);
            PROMPT_STATE
                .lock()
                .unwrap()
                .clients
                .insert(client.to_string(), cfg);
            let original = request()
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .bytes()
                .await
                .unwrap();
            assert_eq!(original.as_ref(), payload.as_bytes());
            PROMPT_STATE
                .lock()
                .unwrap()
                .clients
                .get_mut(client)
                .unwrap()
                .overrides_enabled = Some(true);
            let rewritten: Value = request()
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(rewritten["system"], expected);
        }
        listener.stop();
        echo.abort();
        PROMPT_STATE.lock().unwrap().clients.remove(client);
    }
}

#[tokio::test]
async fn loopback_proxy_decompresses_gzip_rewrites_prompt_and_streams_sse() {
    let upstream_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let (captured_tx, captured_rx) = oneshot::channel::<Value>();
    let captured_tx = Arc::new(Mutex::new(Some(captured_tx)));

    tokio::spawn(async move {
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let io = TokioIo::new(stream);
        let tx = captured_tx.clone();
        let svc = hyper::service::service_fn(move |req: Request<Incoming>| {
            let tx = tx.clone();
            async move {
                let bytes = req.into_body().collect().await.unwrap().to_bytes();
                let json_val: Value = serde_json::from_slice(&bytes).unwrap();
                if let Some(sender) = tx.lock().unwrap().take() {
                    let _ = sender.send(json_val);
                }
                let sse = "event: message_start\ndata: {\"type\":\"message_start\"}\n\n";
                let response: Response<BoxBody<Bytes, Infallible>> = Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, "text/event-stream")
                    .body(Full::new(Bytes::from(sse)).map_err(|e| match e {}).boxed())
                    .unwrap();
                Ok::<_, Infallible>(response)
            }
        });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(io, svc)
            .await;
    });

    {
        let mut guard = PROMPT_STATE.lock().unwrap();
        guard.clients.insert(
            "zcode-test-isolated".to_string(),
            sample_cfg(
                Some((
                    "Proxy Injected System Prompt",
                    PromptRewriteMode::Replace,
                    true,
                )),
                &[],
            ),
        );
    }

    let (proxy_port, running) =
        spawn_listener_for_client("zcode-test-isolated", 0, Some(upstream_port), None)
            .await
            .unwrap();

    let payload = serde_json::to_vec(&json!({
        "model": "glm-5.3",
        "max_tokens": 4096,
        "tools": [{"name": "Bash"}, {"name": "Read"}],
        "system": "Original ZCode System",
        "messages": [{"role": "user", "content": "ping"}]
    }))
    .unwrap();
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&payload).unwrap();
    let compressed = gz.finish().unwrap();

    let resp = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://127.0.0.1:{proxy_port}/v1/messages"))
        .header("content-type", "application/json")
        .header("content-encoding", "gzip")
        .body(compressed)
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let text = resp.text().await.unwrap();
    assert!(text.contains("message_start"));

    let captured = captured_rx.await.unwrap();
    assert_eq!(captured["system"], "Proxy Injected System Prompt");

    running.stop();
    {
        let mut guard = PROMPT_STATE.lock().unwrap();
        guard.clients.remove("zcode-test-isolated");
        guard.active_ports.remove("zcode-test-isolated");
    }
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
