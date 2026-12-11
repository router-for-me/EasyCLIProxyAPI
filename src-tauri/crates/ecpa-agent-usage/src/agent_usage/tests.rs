use super::*;
use chrono::TimeZone;
use serde_json::json;

struct TestUsageSource(PathBuf);

impl TestUsageSource {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join("ecpa-agent-usage-tests").join(format!("cpa-agent-usage-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self, rel: &str) -> PathBuf { self.0.join(rel) }
    fn write_bytes(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        p
    }
    fn write_jsonl(&self, rel: &str, lines: &[Value]) -> PathBuf {
        let mut s = lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        s.push('\n');
        self.write_bytes(rel, s.as_bytes())
    }
    fn write_sqlite(&self, rel: &str, schema: &str, seed: impl FnOnce(&Connection)) -> PathBuf {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let conn = Connection::open(&p).unwrap();
        conn.execute_batch(schema).unwrap();
        seed(&conn);
        p
    }
    fn read(&self, source: &str, path: &Path) -> FileDelta {
        let mut delta = FileDelta::default();
        read_usage_file(path, source, &mut delta).unwrap();
        delta
    }
    fn read_with(&self, source: &str, path: &Path, ctx: &mut SourceSyncContext) -> FileDelta {
        let mut delta = FileDelta::default();
        read_usage_file_with_context(path, source, ctx, &mut delta).unwrap();
        delta
    }
}

impl Drop for TestUsageSource {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn local_ts(y: i32, m: u32, d: u32, h: u32) -> String { Local.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap().to_rfc3339() }
fn local_ms(y: i32, m: u32, d: u32, h: u32) -> i64 { Local.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap().timestamp_millis() }
fn zstd_frame(bytes: &[u8]) -> Vec<u8> { zstd::stream::encode_all(bytes, 1).unwrap() }

fn delta_total(delta: &FileDelta) -> UsageCounter {
    let mut total = UsageCounter::default();
    for c in delta.daily.values() { add_counter(&mut total, c); }
    total
}

fn daily<'a>(delta: &'a FileDelta, day: &str, model: &str) -> &'a UsageCounter {
    delta.daily.get(&(day.into(), model.into())).unwrap_or_else(|| panic!("missing ({day}, {model}) in {:?}", delta.daily.keys().collect::<Vec<_>>()))
}

fn assert_tokens(c: &UsageCounter, in_: u64, out: u64, cr: u64, cc: u64, rsn: u64, tot: u64, samples: u64) {
    assert_eq!((c.input_tokens, c.output_tokens, c.cache_read_tokens, c.cache_creation_tokens, c.reasoning_tokens, c.total_tokens, c.samples), (in_, out, cr, cc, rsn, tot, samples));
}

fn assert_cost(c: &UsageCounter, expected: f64, rep_samples: u64) {
    assert!((c.reported_cost_usd - expected).abs() < 1e-9, "got {} expected {expected}", c.reported_cost_usd);
    assert_eq!(c.reported_samples, rep_samples);
}

fn pb_varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 { b |= 0x80; }
        out.push(b);
        if v == 0 { return out; }
    }
}
fn pb_len(f: u64, p: &[u8]) -> Vec<u8> { [pb_varint((f << 3) | 2), pb_varint(p.len() as u64), p.to_vec()].concat() }
fn pb_u64(f: u64, v: u64) -> Vec<u8> { [pb_varint(f << 3), pb_varint(v)].concat() }

fn antigravity_gen_meta(model: &str, tiered: Option<&str>, step: Option<u64>) -> Vec<u8> {
    let mut inner = pb_len(19, model.as_bytes());
    if let Some(t) = tiered { inner.extend(pb_len(21, t.as_bytes())); }
    if let Some(s) = step { inner.extend(pb_len(20, &[pb_len(1, b"last_step_index"), pb_len(2, s.to_string().as_bytes())].concat())); }
    pb_len(1, &inner)
}
fn antigravity_step_meta(gen_index: u64) -> Vec<u8> { pb_len(20, &if gen_index == 0 { Vec::new() } else { pb_u64(3, gen_index) }) }

// ---------------------------------------------------------------------------
// Codex tests
// ---------------------------------------------------------------------------

#[test]
fn codex_deduplicates_reemissions_forks_zst_and_prefers_last_usage() {
    let ts = local_ts(2026, 10, 29, 12);
    let tc = |limit: Option<&str>, total: Value, last: Value| {
        let mut p = json!({"type": "token_count", "info": {"total_token_usage": total, "last_token_usage": last}});
        if let Some(l) = limit { p["rate_limits"] = json!({"limit_id": l}); }
        json!({"timestamp": ts, "type": "event_msg", "payload": p})
    };

    // 1. Rate-limit re-emission dedup + cache_write subtraction + model normalization
    let fx = TestUsageSource::new("codex-dedup");
    let u = json!({"input_tokens": 1000, "cached_input_tokens": 600, "cache_write_input_tokens": 100, "output_tokens": 200, "reasoning_output_tokens": 50});
    let snap = tc(Some("primary"), u.clone(), u.clone());
    let dup = tc(Some("secondary"), u.clone(), u);
    let settings = json!({"timestamp": ts, "type": "event_msg", "payload": {"type": "thread_settings_applied", "thread_settings": {"model": "openai/GPT-5.3-Codex-2026-08-01"}}});
    let p = fx.write_jsonl(".codex/sessions/2026/10/29/rollout-1.jsonl", &[settings, snap.clone(), snap, dup]);
    let delta = fx.read("codex", &p);
    assert_tokens(&delta_total(&delta), 300, 200, 600, 100, 50, 1200, 1);
    assert!(delta.daily.contains_key(&("2026-10-29".into(), "gpt-5.3-codex".into())));

    // 2. Fork replay stripping + token_usage_record recovery after zero last_token_usage
    let fx = TestUsageSource::new("codex-fork");
    let turn_ctx = json!({"type": "turn_context", "payload": {"info": {"model": "gpt-5.4"}}});
    let ev1_u = json!({"input_tokens": 500, "cached_input_tokens": 100, "output_tokens": 50});
    let ev1 = tc(None, ev1_u.clone(), ev1_u);
    let compact = json!({"timestamp": ts, "type": "event_msg", "payload": {"type": "token_usage_record", "token_usage": {"input_tokens": 200, "cached_input_tokens": 50, "output_tokens": 30}}});
    let zero_after = tc(None, json!({"input_tokens": 700, "cached_input_tokens": 150, "output_tokens": 80}), json!({"input_tokens": 0, "cached_input_tokens": 0, "output_tokens": 0}));
    let parent = fx.write_jsonl(".codex/sessions/2026/10/29/rollout-parent.jsonl", &[json!({"type": "session_meta", "payload": {"id": "thread-parent"}}), turn_ctx.clone(), ev1.clone()]);
    let child = fx.write_jsonl(".codex/sessions/2026/10/29/rollout-child.jsonl", &[json!({"type": "session_meta", "payload": {"id": "thread-child", "forked_from_id": "thread-parent"}}), turn_ctx, ev1.clone(), compact, zero_after]);
    let mut ctx = build_source_context("codex", &[parent, child.clone()], true);
    assert_tokens(&delta_total(&fx.read_with("codex", &child, &mut ctx)), 150, 30, 50, 0, 0, 230, 1);

    // 3. .zst rollouts + sibling deduplication + logical key
    let fx = TestUsageSource::new("codex-zst");
    let line = format!("{}\n", json!({"timestamp": ts, "type": "event_msg", "payload": {"type": "token_count", "info": {"last_token_usage": {"input_tokens": 200, "cached_input_tokens": 40, "output_tokens": 25}}}}));
    let zst_only = fx.write_bytes(".codex/sessions/2026/10/29/rollout-old.jsonl.zst", &zstd_frame(line.as_bytes()));
    let plain = fx.write_bytes(".codex/sessions/2026/10/29/rollout-both.jsonl", line.as_bytes());
    let zst_dup = fx.write_bytes(".codex/sessions/2026/10/29/rollout-both.jsonl.zst", &zstd_frame(line.as_bytes()));
    let files = source_files(&fx.0, "codex");
    assert_eq!(files.len(), 2);
    assert!(files.contains(&zst_only) && files.contains(&plain) && !files.contains(&zst_dup));
    assert_eq!(logical_file_key("codex", &zst_only), "codex:rollout-old.jsonl");
    assert_tokens(&delta_total(&fx.read("codex", &zst_only)), 160, 25, 40, 0, 0, 225, 1);

    // 4. Prefers last_token_usage without total_token_usage inflation
    let (c, _) = codex::extract_single_token_count(&json!({"payload": {"type": "token_count", "info": {
        "total_token_usage": {"input_tokens": 800000000, "output_tokens": 1000000, "cached_input_tokens": 700000000, "total_tokens": 801000000},
        "last_token_usage": {"input_tokens": 500, "output_tokens": 50, "cached_input_tokens": 100, "total_tokens": 550}
    }}})).unwrap();
    assert_tokens(&c, 400, 50, 100, 0, 0, 550, 1);

    // 5. UUID-named fork dedups against present parent and survives pruned parent
    let fx = TestUsageSource::new("codex-uuid-fork");
    let (pid, cid, oid, missing) = ("019a0000-0000-7000-8000-000000000001", "019a0000-0000-7000-8000-000000000002", "019a0000-0000-7000-8000-000000000003", "019a0000-0000-7000-8000-000000000099");
    let tctx = json!({"timestamp": ts, "type": "turn_context", "payload": {"model": "gpt-5.4"}});
    let ev2 = tc(None, json!({"input_tokens": 800, "cached_input_tokens": 200, "output_tokens": 90}), json!({"input_tokens": 300, "cached_input_tokens": 100, "output_tokens": 40}));
    let p_path = fx.write_jsonl(&format!(".codex/sessions/2026/10/29/rollout-2026-10-29T12-00-00-{pid}.jsonl"), &[json!({"timestamp": ts, "type": "session_meta", "payload": {"id": pid}}), tctx.clone(), ev1.clone()]);
    let c_path = fx.write_jsonl(&format!(".codex/sessions/2026/10/29/rollout-2026-10-29T12-05-00-{cid}.jsonl"), &[json!({"timestamp": ts, "type": "session_meta", "payload": {"id": cid, "forked_from_id": pid}}), tctx.clone(), ev1, ev2.clone()]);
    let o_path = fx.write_jsonl(&format!(".codex/sessions/2026/10/29/rollout-2026-10-29T12-10-00-{oid}.jsonl"), &[json!({"timestamp": ts, "type": "session_meta", "payload": {"id": oid, "forked_from_id": missing}}), tctx, ev2]);
    let mut ctx = build_source_context("codex", &[p_path.clone(), c_path.clone(), o_path.clone()], true);
    assert_eq!(delta_total(&fx.read_with("codex", &p_path, &mut ctx)).total_tokens, 550);
    for path in [&c_path, &o_path] {
        let tot = delta_total(&fx.read_with("codex", path, &mut ctx));
        assert_eq!((tot.samples, tot.total_tokens), (1, 340));
    }
}

// ---------------------------------------------------------------------------
// JSONL collectors (Claude, Copilot, Kimi, Gemini, OMP, WorkBuddy, CodeBuddy, GrokBuild, malformed)
// ---------------------------------------------------------------------------

#[test]
fn jsonl_collectors_parse_filter_dedup_and_normalize_tokens() {
    let ts = local_ts(2026, 10, 29, 12);

    // Claude: assistant filter, stop_reason priority, 1h cache creation
    let fx = TestUsageSource::new("claude");
    let p = fx.write_jsonl(".claude/projects/proj/session.jsonl", &[
        json!({"type": "progress", "timestamp": ts, "message": {"id": "m0", "model": "claude-opus-4-6", "usage": {"input_tokens": 999, "output_tokens": 999}}}),
        json!({"type": "assistant", "timestamp": ts, "message": {"id": "m1", "model": "claude-opus-4-6", "stop_reason": null, "usage": {"input_tokens": 100, "output_tokens": 5}}}),
        json!({"type": "assistant", "timestamp": ts, "message": {"id": "m1", "model": "claude-opus-4-6", "stop_reason": "end_turn", "usage": {"input_tokens": 100, "output_tokens": 40, "cache_read_input_tokens": 500, "cache_creation_input_tokens": 1000, "cache_creation": {"ephemeral_5m_input_tokens": 400, "ephemeral_1h_input_tokens": 600}}}}),
        json!({"type": "assistant", "timestamp": ts, "message": {"id": "m2", "model": "claude-haiku-4-5", "stop_reason": null, "usage": {"input_tokens": 20, "output_tokens": 10}}}),
    ]);
    let d = fx.read("claude", &p);
    let opus = daily(&d, "2026-10-29", "claude-opus-4-6");
    assert_tokens(opus, 100, 40, 500, 1000, 0, 1640, 1);
    assert_eq!(opus.cache_creation_1h_tokens, 600);
    assert_eq!(daily(&d, "2026-10-29", "claude-haiku-4-5").total_tokens, 30);

    // Copilot: tokenDetails + fallback subtraction + id/sequence dedup + non-usage ignore
    let fx = TestUsageSource::new("copilot");
    let usage_ev = json!({"id": "ev-1", "type": "session.usage_record", "timestamp": ts, "data": {"usage": {
        "model": "claude-sonnet-4-6", "inputTokens": 1000, "outputTokens": 80, "cacheReadTokens": 700, "cacheWriteTokens": 100,
        "copilotUsage": {"tokenDetails": [{"tokenType": "input", "tokenCount": 200}, {"tokenType": "cache_read", "tokenCount": 700}, {"tokenType": "cache_write", "tokenCount": 100}, {"tokenType": "output", "tokenCount": 80}]}
    }}});
    let fallback_ev = json!({"type": "session.usage_record", "timestamp": ts, "data": {"usage": {"model": "gpt-5.4", "inputTokens": 500, "outputTokens": 50, "cacheReadTokens": 300, "cacheWriteTokens": 50, "accounting": {"sequence": 2}}}});
    let ignored_ev = json!({"id": "ev-3", "type": "assistant.message", "timestamp": ts, "data": {"usage": {"inputTokens": 9999, "outputTokens": 9999}}});
    let p = fx.write_jsonl(".copilot/session-state/sess-1/events.jsonl", &[usage_ev.clone(), usage_ev, fallback_ev.clone(), fallback_ev, ignored_ev]);
    let d = fx.read("copilot", &p);
    assert_tokens(daily(&d, "2026-10-29", "claude-sonnet-4-6"), 200, 80, 700, 100, 0, 1080, 1);
    assert_tokens(daily(&d, "2026-10-29", "gpt-5.4"), 150, 50, 300, 50, 0, 550, 1);

    // Kimi: resolves real model, dedups step.end vs projection, dates by request completion
    let fx = TestUsageSource::new("kimi");
    let (req_ms, commit_ms) = (local_ms(2026, 10, 29, 10), local_ms(2026, 10, 29, 11));
    let u = json!({"inputOther": 100, "output": 40, "inputCacheRead": 60, "inputCacheCreation": 10});
    let p = fx.write_jsonl(".kimi/sessions/ws/sess/agents/main/wire.jsonl", &[
        json!({"type": "context.append_loop_event", "time": req_ms, "event": {"type": "step.begin", "uuid": "s1", "turnId": "t1", "step": 1}}),
        json!({"type": "llm.request", "time": req_ms, "kind": "loop", "turnStep": "t1.1", "model": "kimi-k2.7-code"}),
        json!({"type": "usage.record", "time": req_ms + 500, "model": "kimi-k2.7-code", "usage": u}),
        json!({"type": "context.append_loop_event", "time": req_ms + 1000, "event": {"type": "step.end", "uuid": "s1", "messageId": "msg-1", "llmFirstTokenLatencyMs": 200, "llmStreamDurationMs": 800, "usage": u}}),
        json!({"type": "agent.message.appended", "time": commit_ms, "message": {"message": {"role": "assistant"}, "meta": {"messageId": "msg-1", "model": {"provider": "agent-loop", "model": "agent-loop"}, "usage": u}}}),
    ]);
    let d = fx.read("kimi", &p);
    assert_tokens(&delta_total(&d), 100, 40, 60, 10, 0, 210, 1);
    assert!(d.daily.contains_key(&("2026-10-29".into(), "kimi-k2.7-code".into())));
    assert!(!d.daily.keys().any(|(_, m)| m == "agent-loop"));
    assert!(d.hourly.contains_key(&("2026-10-29".into(), 10, "kimi-k2.7-code".into())));

    // Gemini: skips json mirror, replays upsert + $rewindTo, normalizes cached & thoughts
    let fx = TestUsageSource::new("gemini");
    fx.write_bytes(".gemini/tmp/proj/chats/session-abc.json", br#"{"messages":[]}"#);
    let p = fx.write_jsonl(".gemini/tmp/proj/chats/session-abc.jsonl", &[
        json!({"id": "1", "type": "user", "timestamp": ts, "tokens": {"input": 999}}),
        json!({"id": "2", "type": "gemini", "timestamp": ts, "model": "gemini-2.5-pro", "tokens": {"input": 1000, "output": 50, "cached": 600, "thoughts": 30}}),
        json!({"id": "2", "type": "gemini", "timestamp": ts, "model": "gemini-2.5-pro", "tokens": {"input": 1000, "output": 80, "cached": 600, "thoughts": 40}}),
        json!({"id": "3", "type": "gemini", "timestamp": ts, "model": "gemini-2.5-pro", "tokens": {"input": 500, "output": 10, "cached": 0, "thoughts": 0}}),
        json!({"$rewindTo": "2"}),
    ]);
    assert_eq!(source_files(&fx.0, "gemini"), vec![p.clone()]);
    assert_tokens(&delta_total(&fx.read("gemini", &p)), 400, 120, 600, 0, 40, 1120, 1);

    // OMP: profile discovery, model_usage responseModel, compaction
    let fx = TestUsageSource::new("omp");
    let p = fx.write_jsonl(".omp/profiles/work/agent/sessions/s1.jsonl", &[
        json!({"type": "title", "title": "test"}),
        json!({"type": "model_usage", "timestamp": ts, "model": "alias", "responseModel": "claude-opus-4-6", "usage": {"input": 50, "output": 20, "cost": {"total": 0.004}}}),
        json!({"type": "compaction", "timestamp": ts, "model": "claude-haiku-4-5", "usage": {"input": 30, "output": 5}}),
    ]);
    assert!(source_files(&fx.0, "omp").contains(&p));
    let d = fx.read("omp", &p);
    let opus = daily(&d, "2026-10-29", "claude-opus-4-6");
    assert_eq!(opus.total_tokens, 70);
    assert_cost(opus, 0.004, 1);
    assert_eq!(delta_total(&d).total_tokens, 105);

    // WorkBuddy & CodeBuddy: subagent discovery, custom prefix strip, rawUsage vs fallback, dedup
    let fx = TestUsageSource::new("buddies");
    let bts = local_ms(2026, 10, 29, 15);
    let wb_p = fx.write_jsonl(".workbuddy-ai/projects/proj/s1/subagents/agent-1.jsonl", &[
        json!({"id": "u1", "timestamp": bts, "type": "message", "role": "user", "providerData": {"rawUsage": {"prompt_tokens": 999}}}),
        json!({"id": "a1", "timestamp": bts, "type": "message", "role": "assistant", "providerData": {
            "requestModelId": "custom-local:deepseek-v4.1-flash",
            "rawUsage": {"prompt_tokens": 1000, "prompt_cache_hit_tokens": 600, "cache_creation_input_tokens": 100, "completion_tokens": 80, "completion_thinking_tokens": 20, "credit": 5.0}
        }}),
    ]);
    assert!(source_files(&fx.0, "workbuddy").contains(&wb_p));
    let wb_d = fx.read("workbuddy", &wb_p);
    let wb = daily(&wb_d, "2026-10-29", "deepseek-v4.1-flash");
    assert_tokens(wb, 300, 80, 600, 100, 20, 1080, 1);
    assert_cost(wb, 0.0, 0);

    let cb_rec = json!({"id": "c1", "sessionId": "s2", "timestamp": bts, "type": "function_call", "providerData": {
        "messageId": "m1", "stepSeq": 1, "model": "custom-proxy:glm-5.3",
        "usage": {"inputTokens": 400, "outputTokens": 50, "inputTokensDetails": [{"cached_tokens": 150}], "outputTokensDetails": [{"reasoning_tokens": 10}]}
    }});
    let cb_p = fx.write_jsonl(".codebuddy/projects/proj/s2.jsonl", &[cb_rec.clone(), cb_rec]);
    assert!(source_files(&fx.0, "codebuddy").contains(&cb_p));
    assert_tokens(daily(&fx.read("codebuddy", &cb_p), "2026-10-29", "glm-5.3"), 250, 50, 150, 0, 10, 450, 1);

    // GrokBuild: turn_completed, modelUsage, costUsdTicks, costIsPartial, prompt_id dedup
    let fx = TestUsageSource::new("grokbuild");
    let ts_secs = local_ms(2026, 10, 29, 17) / 1000;
    let turn_full = json!({"method": "_x.ai/session/update", "timestamp": ts_secs, "params": {"update": {
        "sessionUpdate": "turn_completed", "prompt_id": "p-1",
        "usage": {"costIsPartial": false, "modelUsage": {"grok-4.6-build": {"inputTokens": 1000, "outputTokens": 200, "cachedReadTokens": 400, "reasoningTokens": 50, "costUsdTicks": 25_000_000u64}}}
    }}});
    let turn_partial = json!({"method": "_x.ai/session/update", "timestamp": ts_secs + 10, "params": {"update": {
        "sessionUpdate": "turn_completed", "prompt_id": "p-2",
        "usage": {"costIsPartial": true, "modelUsage": {"grok-4.7-build": {"inputTokens": 500, "outputTokens": 100, "cachedReadTokens": 100, "costUsdTicks": 1_000_000u64}}}
    }}});
    let progress = json!({"method": "_x.ai/session/update", "timestamp": ts_secs + 20, "params": {"update": {"sessionUpdate": "turn_progress", "usage": {"inputTokens": 9999, "outputTokens": 9999}}}});
    let p = fx.write_jsonl(".grok/sessions/proj/sess-1/updates.jsonl", &[turn_full.clone(), turn_full, turn_partial, progress]);
    assert_eq!(source_files(&fx.0, "grokbuild"), vec![p.clone()]);
    let d = fx.read("grokbuild", &p);
    let g46 = daily(&d, "2026-10-29", "grok-4.6-build");
    assert_tokens(g46, 600, 200, 400, 0, 50, 1200, 1);
    assert!((g46.reported_cost_usd - 0.0025).abs() < 1e-12 && g46.reported_samples == 1);
    let g47 = daily(&d, "2026-10-29", "grok-4.7-build");
    assert_eq!(g47.input_tokens, 400);
    assert_cost(g47, 0.0, 0);

    // Malformed lines ignored without leaking prompt content
    let fx = TestUsageSource::new("malformed");
    let p = fx.write_bytes("bad.jsonl", b"not json\n{\"usage\":{\"input_tokens\":1,\"output_tokens\":2},\"time\":\"2026-10-29T12:00:00Z\",\"model\":\"safe\",\"prompt\":\"private\"}\n");
    let d = fx.read("kimi", &p);
    assert_eq!(delta_total(&d).total_tokens, 3);
    assert!(!serde_json::to_string(&d.daily.keys().collect::<Vec<_>>()).unwrap().contains("private"));
}

// ---------------------------------------------------------------------------
// Multi-file, cross-file dedup, and zstd frame collectors (StepCode, Pi, DSH)
// ---------------------------------------------------------------------------

#[test]
fn multifile_and_zstd_collectors_dedup_and_recover() {
    // StepCode: assistant filter, malformed tail, cross-file fork dedup
    let fx = TestUsageSource::new("stepcode");
    let ts = local_ms(2026, 12, 2, 9);
    let asst = json!({"type": "message", "id": "1f01ca1e", "message": {"role": "assistant", "model": "step-5", "timestamp": ts,
        "usage": {"input": 100, "output": 20, "reasoning": 6, "cacheRead": 40, "cacheWrite": 10, "totalTokens": 170, "cost": {"total": 0.005}}}});
    let user = json!({"type": "message", "message": {"role": "user", "timestamp": ts, "usage": {"input": 999}}});
    let first = fx.write_bytes(".stepcode/agent/sessions/workspace/first.jsonl", format!("{{\"type\":\"session\"}}\n{asst}\n{user}\n{{").as_bytes());
    let fork = fx.write_jsonl(".stepcode/agent/sessions/workspace/fork.jsonl", &[asst]);
    let mut ctx = SourceSyncContext::default();
    let d1 = fx.read_with("stepcode", &first, &mut ctx);
    let row = daily(&d1, "2026-12-02", "step-5");
    assert_tokens(row, 100, 20, 40, 10, 6, 170, 1);
    assert_cost(row, 0.005, 1);
    assert_eq!(d1.hourly.keys().next().unwrap().1, 9);
    assert!(fx.read_with("stepcode", &fork, &mut ctx).daily.is_empty());
    assert!(source_uses_cross_file_dedup("stepcode") && SOURCE_NAMES.contains(&"stepcode"));

    // Pi: skips known subagent sessionFile and counts embedded subagent messages
    let fx = TestUsageSource::new("pi-subagent");
    let ts = local_ts(2026, 10, 29, 12);
    let child = fx.write_jsonl(".pi/agent/sessions/child.jsonl", &[
        json!({"type": "session", "id": "child"}),
        json!({"type": "message", "timestamp": ts, "message": {"role": "assistant", "model": "claude-sonnet-4-6", "usage": {"input": 100, "output": 20, "cacheRead": 50, "cacheWrite": 10, "cost": {"total": 0.005}}}}),
    ]);
    let parent = fx.write_jsonl(".pi/agent/sessions/parent.jsonl", &[
        json!({"type": "session", "id": "parent"}),
        json!({"type": "message", "timestamp": ts, "message": {"role": "toolResult", "toolName": "subagent", "details": {"mode": "parallel", "results": [
            {"sessionFile": child.to_string_lossy(), "usage": {"input": 100, "output": 20, "cacheRead": 50, "cacheWrite": 10}},
            {"messages": [{"role": "assistant", "model": "gpt-5.4", "usage": {"input": 40, "output": 10, "cost": {"total": 0.002}}}]}
        ]}}}),
    ]);
    let all = source_files(&fx.0, "pi");
    let mut ctx = build_source_context("pi", &all, false);
    let tot = delta_total(&fx.read_with("pi", &parent, &mut ctx));
    assert_tokens(&tot, 40, 10, 0, 0, 0, 50, 1);
    assert_cost(&tot, 0.002, 1);

    // DSH: concatenated zstd frames + torn trailer + route prefix stripping
    let fx = TestUsageSource::new("dsh");
    let dts = local_ms(2026, 10, 29, 16);
    let f1 = format!("{}\n", json!({"type": "assistant/message", "time": dts, "data": {"message": {"id": "dsh-m1", "source": {"model": "global:deepseek-v4.1-flash"}}, "usage": {"inputTokens": 200, "outputTokens": 60, "cacheReadTokens": 800, "cacheWriteTokens": 0}}}));
    let f2 = format!("{}\n", json!({"type": "assistant/message", "time": dts + 1000, "data": {"message": {"id": "dsh-m2", "source": {"model": "deepseek-flash"}}, "usage": {"inputTokens": 100, "outputTokens": 40, "cacheReadTokens": 0, "cacheWriteTokens": 0}}}));
    let blob = [zstd_frame(f1.as_bytes()), zstd_frame(f2.as_bytes()), vec![0x28, 0xB5, 0x2F, 0xFD, 0x04]].concat();
    let p = fx.write_bytes(".dsh/sessions/proj/sess-1/session.v4.jsonl.zstd", &blob);
    assert_eq!(source_files(&fx.0, "dsh"), vec![p.clone()]);
    let d = fx.read("dsh", &p);
    assert_tokens(&delta_total(&d), 300, 100, 800, 0, 0, 1200, 2);
    assert!(d.daily.contains_key(&("2026-10-29".into(), "deepseek-v4.1-flash".into())));
}

// ---------------------------------------------------------------------------
// Antigravity tests
// ---------------------------------------------------------------------------

#[test]
fn antigravity_filters_steps_resolves_native_db_and_labels() {
    let fx = TestUsageSource::new("agy-native");
    let session = "11111111-1111-1111-1111-111111111111";
    let ts = local_ts(2026, 11, 17, 3);
    let transcript = fx.write_jsonl(&format!(".gemini/antigravity/brain/{session}/.system_generated/logs/transcript.jsonl"), &[
        json!({"step_index": 0, "type": "USER_INPUT", "source": "USER_EXPLICIT", "created_at": ts, "content": "<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from None to Orchestrator (Carbon). No need to comment.\n</USER_SETTINGS_CHANGE>"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "RUNNING", "created_at": ts, "input_tokens": 50, "output_tokens": 5}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": ts, "input_tokens": 100, "output_tokens": 20}),
        json!({"step_index": 2, "type": "CHECKPOINT", "status": "DONE", "created_at": ts, "input_tokens": 999, "output_tokens": 999}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-flash-worker-agy", "created_at": ts, "input_tokens": 200, "output_tokens": 30}),
    ]);
    fx.write_sqlite(
        &format!(".gemini/antigravity/conversations/{session}.db"),
        "CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, metadata BLOB);
         CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);",
        |db| {
            db.execute("INSERT INTO steps VALUES (1, 15, ?1)", [antigravity_step_meta(0)]).unwrap();
            db.execute("INSERT INTO steps VALUES (3, 15, ?1)", [antigravity_step_meta(1)]).unwrap();
            db.execute("INSERT INTO gen_metadata VALUES (0, ?1)", [antigravity_gen_meta("gemini-pro-orchestrator", Some("Orchestrator (Carbon)"), None)]).unwrap();
            db.execute("INSERT INTO gen_metadata VALUES (1, ?1)", [antigravity_gen_meta("gemini-flash-worker-agy", Some("gemini-4-hydrogen-high"), None)]).unwrap();
        },
    );
    let d = fx.read("antigravity", &transcript);
    assert_tokens(daily(&d, "2026-11-17", "gemini-4-carbon"), 100, 20, 0, 0, 0, 120, 1);
    assert_tokens(daily(&d, "2026-11-17", "gemini-4-hydrogen-high"), 200, 30, 0, 0, 0, 230, 1);
    assert_eq!(delta_total(&d).total_tokens, 350);

    for (label, expected) in [
        ("Gemini 4 Neon (XHigh)", "gemini-4-neon-xhigh"),
        ("Gemini 3.8 Flash (Dynamic)", "gemini-3.8-flash-tiered"),
        ("Claude Sonnet 5.5 (Max)", "claude-sonnet-5-5-max"),
    ] {
        assert_eq!(antigravity::model_id_of(label), expected);
    }
    assert!(antigravity::parse_model_label("Unknown Model").is_none());
    for internal_enum in ["MODEL_PLACEHOLDER_M18", "MODEL_GOOGLE_GEMINI_INTERNAL_BYOM", "MODEL_CLAUDE_4_5_SONNET"] {
        assert!(!antigravity::is_valid_model_id(internal_enum), "should reject {internal_enum}");
        assert!(antigravity::parse_model_label(internal_enum).is_none(), "should reject {internal_enum}");
    }
    for valid in ["gpt-6.2-astra", "gemini-api://models/gpt-6.2-astra", "model-a", "model_v1"] {
        assert!(antigravity::is_valid_model_id(valid), "should accept {valid}");
    }

    let acp = fx.write_bytes(".gemini/antigravity-acp/brain/sess-acp/.system_generated/logs/transcript.jsonl", b"{}\n");
    assert!(source_files(&fx.0, "antigravity").contains(&acp));

    let orca = fx.write_bytes("Library/Application Support/orca/agy-sessions/slot-a/brain/sess-orca/.system_generated/logs/transcript.jsonl", b"{}\n");
    assert!(source_files(&fx.0, "antigravity").contains(&orca));
}

#[test]
fn antigravity_resolves_internal_model_enums_from_native_db_and_settings() {
    let fx = TestUsageSource::new("agy-internal-enum");
    let ts = local_ts(2026, 12, 11, 10);

    // 1. Mixed session: starts on Gemini 4 Neon (High), then switches to BYOM (empty target)
    //    with MODEL_GOOGLE_GEMINI_INTERNAL_BYOM in transcript and real model in companion .db.
    let s1 = "22222222-2222-2222-2222-222222222222";
    let t1 = fx.write_jsonl(&format!(".gemini/antigravity/brain/{s1}/.system_generated/logs/transcript.jsonl"), &[
        json!({"step_index": 0, "type": "USER_INPUT", "source": "USER_EXPLICIT", "created_at": ts, "content": "<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from None to Gemini 4 Neon (High). No need to comment.\n</USER_SETTINGS_CHANGE>"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "created_at": ts, "input_tokens": 100, "output_tokens": 20}),
        json!({"step_index": 2, "type": "USER_INPUT", "source": "USER_EXPLICIT", "created_at": ts, "content": "<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from Gemini 4 Neon (High) to . No need to comment.\n</USER_SETTINGS_CHANGE>"}),
        json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "MODEL_GOOGLE_GEMINI_INTERNAL_BYOM", "created_at": ts, "input_tokens": 300, "output_tokens": 40, "cache_read_tokens": 200}),
        json!({"step_index": 5, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "MODEL_GOOGLE_GEMINI_INTERNAL_BYOM", "created_at": ts, "input_tokens": 150, "output_tokens": 25}),
    ]);
    fx.write_sqlite(
        &format!(".gemini/antigravity/conversations/{s1}.db"),
        "CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, metadata BLOB);
         CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);",
        |db| {
            db.execute("INSERT INTO steps VALUES (3, 15, ?1)", [antigravity_step_meta(0)]).unwrap();
            db.execute("INSERT INTO steps VALUES (5, 15, ?1)", [antigravity_step_meta(1)]).unwrap();
            db.execute("INSERT INTO gen_metadata VALUES (0, ?1)", [antigravity_gen_meta("gpt-6.2-astra", None, None)]).unwrap();
            // Internal enum in tiered field (f21) must be ignored so base field (f19) wins.
            db.execute("INSERT INTO gen_metadata VALUES (1, ?1)", [antigravity_gen_meta("gpt-6.2-astra", Some("MODEL_GOOGLE_GEMINI_INTERNAL_BYOM"), None)]).unwrap();
        },
    );
    let d1 = fx.read("antigravity", &t1);
    assert_tokens(daily(&d1, "2026-12-11", "gemini-4-neon-high"), 100, 20, 0, 0, 0, 120, 1);
    assert_tokens(daily(&d1, "2026-12-11", "gpt-6.2-astra"), 450, 65, 200, 0, 0, 715, 2);
    assert!(d1.daily.keys().all(|(_, m)| !m.starts_with("MODEL_")));

    // 2. Switched to BYOM with missing .db: must fall back to empty model rather than leaking
    //    either MODEL_GOOGLE_GEMINI_INTERNAL_BYOM or the stale prior Gemini 4 Neon (High) selection.
    let s2 = "33333333-3333-3333-3333-333333333333";
    let t2 = fx.write_jsonl(&format!(".gemini/antigravity/brain/{s2}/.system_generated/logs/transcript.jsonl"), &[
        json!({"step_index": 0, "type": "USER_INPUT", "source": "USER_EXPLICIT", "created_at": ts, "content": "<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from None to Gemini 4 Neon (High). No need to comment.\n</USER_SETTINGS_CHANGE>"}),
        json!({"step_index": 1, "type": "USER_INPUT", "source": "USER_EXPLICIT", "created_at": ts, "content": "<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from Gemini 4 Neon (High) to . No need to comment.\n</USER_SETTINGS_CHANGE>"}),
        json!({"step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "MODEL_GOOGLE_GEMINI_INTERNAL_BYOM", "created_at": ts, "input_tokens": 80, "output_tokens": 10}),
    ]);
    let d2 = fx.read("antigravity", &t2);
    assert_tokens(daily(&d2, "2026-12-11", ""), 80, 10, 0, 0, 0, 90, 1);

    // 3. Legacy internal placeholder without .db still falls back to active valid Model Selection.
    let s3 = "44444444-4444-4444-4444-444444444444";
    let t3 = fx.write_jsonl(&format!(".gemini/antigravity/brain/{s3}/.system_generated/logs/transcript.jsonl"), &[
        json!({"step_index": 0, "type": "USER_INPUT", "source": "USER_EXPLICIT", "created_at": ts, "content": "<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from None to Gemini 4 Neon (High). No need to comment.\n</USER_SETTINGS_CHANGE>"}),
        json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "MODEL_PLACEHOLDER_M18", "created_at": ts, "input_tokens": 60, "output_tokens": 15}),
    ]);
    let d3 = fx.read("antigravity", &t3);
    assert_tokens(daily(&d3, "2026-12-11", "gemini-4-neon-high"), 60, 15, 0, 0, 0, 75, 1);
}

// ---------------------------------------------------------------------------
// SQLite collectors (OpenCode, MCode, ZCode, Proxy Codex fallback)
// ---------------------------------------------------------------------------

#[test]
fn sqlite_collectors_and_proxy_fallback() {
    // OpenCode: merges v1+v2, skips incomplete, adds reasoning, keeps native cost
    let fx = TestUsageSource::new("opencode");
    let ts = local_ms(2026, 10, 29, 12);
    let db = fx.write_sqlite(
        ".local/share/opencode/opencode.db",
        "CREATE TABLE message (id TEXT PRIMARY KEY, time_created INTEGER, time_updated INTEGER, data TEXT);
         CREATE TABLE session_message (id TEXT PRIMARY KEY, type TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);",
        |c| {
            c.execute("INSERT INTO message VALUES ('m1', ?1, ?2, ?3)", rusqlite::params![ts, ts + 100, json!({"role": "assistant", "modelID": "claude-sonnet-4-6", "time": {"created": ts, "completed": ts + 100}, "tokens": {"input": 100, "output": 20, "reasoning": 0, "cache": {"read": 0, "write": 0}}, "cost": 0.01}).to_string()]).unwrap();
            c.execute("INSERT INTO session_message VALUES ('m1', 'assistant', ?1, ?2, ?3)", rusqlite::params![ts, ts + 200, json!({"modelID": "claude-sonnet-4-6", "time": {"created": ts, "completed": ts + 200}, "tokens": {"input": 100, "output": 30, "reasoning": 15, "cache": {"read": 50, "write": 10}}, "cost": 0.025}).to_string()]).unwrap();
            c.execute("INSERT INTO session_message VALUES ('m2', 'assistant', ?1, ?2, ?3)", rusqlite::params![ts, ts + 200, json!({"modelID": "claude-sonnet-4-6", "time": {"created": ts}, "tokens": {"input": 999, "output": 999}}).to_string()]).unwrap();
            c.execute("INSERT INTO session_message VALUES ('m3', 'compaction', ?1, ?2, ?3)", rusqlite::params![ts, ts + 300, json!({"status": "completed", "modelID": "claude-haiku-4-5", "time": {"created": ts, "completed": ts + 300}, "tokens": {"input": 40, "output": 10, "reasoning": 0, "cache": {"read": 0, "write": 0}}, "cost": 0.002}).to_string()]).unwrap();
        },
    );
    let d = fx.read("opencode", &db);
    let sonnet = daily(&d, "2026-10-29", "claude-sonnet-4-6");
    assert_tokens(sonnet, 100, 45, 50, 10, 15, 205, 1);
    assert_cost(sonnet, 0.025, 1);
    assert_eq!(daily(&d, "2026-10-29", "claude-haiku-4-5").total_tokens, 50);

    // MCode: runtime sqlite + missing model recovery from pi history
    let fx = TestUsageSource::new("mcode");
    let ts = local_ms(2026, 10, 29, 14);
    let db = fx.write_sqlite(
        ".minimax/v2/sqlite/runtime-state.sqlite",
        "CREATE TABLE local_runtime_token_usage (id INTEGER PRIMARY KEY, session_id TEXT NOT NULL, model TEXT, ts INTEGER NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_write_tokens INTEGER NOT NULL, cost_usd REAL);
         CREATE TABLE local_runtime_pi_history_rows (session_id TEXT NOT NULL, created_at_ms INTEGER NOT NULL, role TEXT NOT NULL, data_json TEXT NOT NULL);",
        |c| {
            c.execute("INSERT INTO local_runtime_token_usage VALUES (1, 's1', 'minimax/MiniMax-M2.7', ?1, 100, 40, 10, 20, 5, 0.012)", [ts]).unwrap();
            c.execute("INSERT INTO local_runtime_token_usage VALUES (2, 's1', NULL, ?1, 60, 20, 0, 10, 0, NULL)", [ts + 1000]).unwrap();
            c.execute("INSERT INTO local_runtime_pi_history_rows VALUES ('s1', ?1, 'assistant', ?2)", rusqlite::params![ts + 1000, json!({"model": "provider/minimax-m3"}).to_string()]).unwrap();
        },
    );
    assert!(source_files(&fx.0, "mcode").contains(&db));
    let d = fx.read("mcode", &db);
    let m27 = daily(&d, "2026-10-29", "MiniMax-M2.7");
    assert_tokens(m27, 100, 50, 20, 5, 10, 175, 1);
    assert_cost(m27, 0.012, 1);
    let m3 = daily(&d, "2026-10-29", "minimax-m3");
    assert_eq!((m3.total_tokens, m3.reported_samples), (90, 0));

    // ZCode: sqlite filtering account providers + custom dataBaseDir discovery
    let fx = TestUsageSource::new("zcode");
    let ts = local_ms(2026, 11, 2, 14);
    let db = fx.write_sqlite(
        "db.sqlite",
        "CREATE TABLE model_usage (id TEXT PRIMARY KEY, started_at INTEGER NOT NULL, model_id TEXT, provider_id TEXT, input_tokens INTEGER, output_tokens INTEGER, cache_read_input_tokens INTEGER, cache_creation_input_tokens INTEGER, reasoning_tokens INTEGER, computed_total_tokens INTEGER);",
        |c| {
            c.execute("INSERT INTO model_usage VALUES ('1', ?1, 'deepseek-v4.1-flash', 'cpa-gui', 100, 20, 30, 10, 5, 120)", [ts]).unwrap();
            c.execute("INSERT INTO model_usage VALUES ('2', ?1, 'GLM-5.3-Flash', 'account:bigmodel-start-plan', 500, 50, 0, 0, 0, 550)", [ts]).unwrap();
        },
    );
    let mut zd = FileDelta::default();
    zcode::read_database(&db, &mut zd).unwrap();
    assert_tokens(&delta_total(&zd), 70, 20, 30, 10, 5, 120, 1);
    assert_eq!(zd.daily.len(), 1);

    let custom = TestUsageSource::new("zcode-custom");
    fx.write_bytes(".zcode/v2/setting.json", json!({"dataBaseDir": custom.0.to_string_lossy()}).to_string().as_bytes());
    assert_eq!(zcode::read_custom_data_dir(&fx.0), Some(custom.0.clone()));
    let cli_db = fx.write_bytes(".zcode/cli/db/db.sqlite", b"");
    assert!(source_files(&fx.0, "zcode").contains(&cli_db));

    // Proxy Codex fallback: only counts Codex executors or unambiguous codex source
    let fx = TestUsageSource::new("proxy");
    let (ts_str, ts_ms) = (local_ts(2026, 10, 29, 12), local_ms(2026, 10, 29, 12));
    let proxy_db = fx.write_sqlite(
        "proxy.db",
        "CREATE TABLE usage_events (timestamp TEXT NOT NULL, timestamp_ms INTEGER NOT NULL, model TEXT NOT NULL, response_model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, source TEXT NOT NULL DEFAULT 'codex', executor_type TEXT NOT NULL DEFAULT 'CodexExecutor');
         CREATE TABLE model_prices (model TEXT PRIMARY KEY, source_model_id TEXT NOT NULL, prompt_per_1m REAL NOT NULL, completion_per_1m REAL NOT NULL, cache_read_per_1m REAL NOT NULL, cache_creation_per_1m REAL NOT NULL);",
        |c| {
            c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'gpt-5', '', 120, 40, 2, 20, 0, 160, 'codex', 'CodexExecutor')", rusqlite::params![ts_str, ts_ms]).unwrap();
            c.execute("INSERT INTO model_prices VALUES ('gpt-5', '', 1.0, 2.0, 0.5, 0.0)", []).unwrap();
            for (src, exec) in [("claude", "ClaudeExecutor"), ("codex", "ClaudeExecutor"), ("claude", "")] {
                c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'other', '', 1000, 1000, 0, 0, 0, 2000, ?3, ?4)", rusqlite::params![ts_str, ts_ms, src, exec]).unwrap();
            }
        },
    );
    let tot = delta_total(&proxy_codex_delta(&proxy_db).unwrap());
    assert_eq!((tot.total_tokens, tot.cache_read_tokens), (160, 20));
    assert!((tot.cost_usd - 0.00019).abs() < 1e-7);
}

// ---------------------------------------------------------------------------
// Scheduler & SyncGuard tests
// ---------------------------------------------------------------------------

#[test]
fn schedules_background_sync_and_sync_guard_exclusivity() {
    let mut prefs = BTreeMap::new();
    assert_eq!(background_interval_millis(&prefs), 0);
    for (raw, expected) in [("300000", 300_000), ("3600000", 3_600_000), ("0", 0), ("invalid", 0)] {
        prefs.insert(SYNC_INTERVAL_PREFERENCE.to_string(), raw.to_string());
        assert_eq!(background_interval_millis(&prefs), expected);
    }
    assert!(!sync_due(0, 0, 1_000) && sync_due(0, 300_000, 1_000));

    let flag = AtomicBool::new(false);
    let guard = SyncGuard::acquire(&flag).unwrap();
    assert!(SyncGuard::acquire(&flag).is_none());
    drop(guard);
    assert!(SyncGuard::acquire(&flag).is_some());
}

// ---------------------------------------------------------------------------
// TPS / speed guards, estimated_latency_ms, add_counter, proxy_codex_delta
// ---------------------------------------------------------------------------

#[test]
fn usage_counter_speed_guards_and_latency_helpers() {
    // Exact generation speed guards
    let c_exact_ok = UsageCounter::new(10, SPEED_MIN_OUTPUT_TOKENS, 0, 0, 0)
        .unwrap()
        .with_exact_generation_ms(Some(SPEED_MIN_GENERATION_MS));
    assert_eq!((c_exact_ok.speed_output_tokens, c_exact_ok.speed_generation_ms), (100, 100));
    assert_eq!((c_exact_ok.est_speed_output_tokens, c_exact_ok.est_speed_duration_ms), (0, 0));

    let c_exact_low_tok = UsageCounter::new(10, SPEED_MIN_OUTPUT_TOKENS - 1, 0, 0, 0)
        .unwrap()
        .with_exact_generation_ms(Some(500));
    assert_eq!((c_exact_low_tok.speed_output_tokens, c_exact_low_tok.speed_generation_ms), (0, 0));

    let c_exact_low_ms = UsageCounter::new(10, 500, 0, 0, 0)
        .unwrap()
        .with_exact_generation_ms(Some(SPEED_MIN_GENERATION_MS - 1));
    assert_eq!((c_exact_low_ms.speed_output_tokens, c_exact_low_ms.speed_generation_ms), (0, 0));

    let c_exact_max_ms_ok = UsageCounter::new(10, 500, 0, 0, 0)
        .unwrap()
        .with_exact_generation_ms(Some(SPEED_ESTIMATE_MAX_DURATION_MS));
    assert_eq!((c_exact_max_ms_ok.speed_output_tokens, c_exact_max_ms_ok.speed_generation_ms), (500, SPEED_ESTIMATE_MAX_DURATION_MS));

    let c_exact_over_max_ms = UsageCounter::new(10, 500, 0, 0, 0)
        .unwrap()
        .with_exact_generation_ms(Some(SPEED_ESTIMATE_MAX_DURATION_MS + 1));
    assert_eq!((c_exact_over_max_ms.speed_output_tokens, c_exact_over_max_ms.speed_generation_ms), (0, 0));

    // Max TPS = 10,000: 1000 tok / 100ms = 10,000 TPS (ok), 1001 tok / 100ms = 10,010 TPS (excluded)
    let c_exact_max_tps_ok = UsageCounter::new(10, 1000, 0, 0, 0)
        .unwrap()
        .with_exact_generation_ms(Some(100));
    assert_eq!((c_exact_max_tps_ok.speed_output_tokens, c_exact_max_tps_ok.speed_generation_ms), (1000, 100));

    let c_exact_over_max_tps = UsageCounter::new(10, 1001, 0, 0, 0)
        .unwrap()
        .with_exact_generation_ms(Some(100));
    assert_eq!((c_exact_over_max_tps.speed_output_tokens, c_exact_over_max_tps.speed_generation_ms), (0, 0));

    let c_exact_none = UsageCounter::new(10, 500, 0, 0, 0)
        .unwrap()
        .with_exact_generation_ms(None);
    assert_eq!((c_exact_none.speed_output_tokens, c_exact_none.speed_generation_ms), (0, 0));

    // Estimated latency speed guards
    let c_est_ok = UsageCounter::new(10, SPEED_ESTIMATE_MIN_OUTPUT_TOKENS, 0, 0, 0)
        .unwrap()
        .with_estimated_latency_ms(Some(SPEED_ESTIMATE_MIN_DURATION_MS));
    assert_eq!((c_est_ok.est_speed_output_tokens, c_est_ok.est_speed_duration_ms), (200, 1000));
    assert_eq!((c_est_ok.speed_output_tokens, c_est_ok.speed_generation_ms), (0, 0));

    let c_est_low_tok = UsageCounter::new(10, SPEED_ESTIMATE_MIN_OUTPUT_TOKENS - 1, 0, 0, 0)
        .unwrap()
        .with_estimated_latency_ms(Some(2000));
    assert_eq!((c_est_low_tok.est_speed_output_tokens, c_est_low_tok.est_speed_duration_ms), (0, 0));

    let c_est_low_ms = UsageCounter::new(10, 500, 0, 0, 0)
        .unwrap()
        .with_estimated_latency_ms(Some(SPEED_ESTIMATE_MIN_DURATION_MS - 1));
    assert_eq!((c_est_low_ms.est_speed_output_tokens, c_est_low_ms.est_speed_duration_ms), (0, 0));

    let c_est_max_ms_ok = UsageCounter::new(10, 500, 0, 0, 0)
        .unwrap()
        .with_estimated_latency_ms(Some(SPEED_ESTIMATE_MAX_DURATION_MS));
    assert_eq!((c_est_max_ms_ok.est_speed_output_tokens, c_est_max_ms_ok.est_speed_duration_ms), (500, SPEED_ESTIMATE_MAX_DURATION_MS));

    let c_est_over_max_ms = UsageCounter::new(10, 500, 0, 0, 0)
        .unwrap()
        .with_estimated_latency_ms(Some(SPEED_ESTIMATE_MAX_DURATION_MS + 1));
    assert_eq!((c_est_over_max_ms.est_speed_output_tokens, c_est_over_max_ms.est_speed_duration_ms), (0, 0));

    let c_est_max_tps_ok = UsageCounter::new(10, 10_000, 0, 0, 0)
        .unwrap()
        .with_estimated_latency_ms(Some(1000));
    assert_eq!((c_est_max_tps_ok.est_speed_output_tokens, c_est_max_tps_ok.est_speed_duration_ms), (10_000, 1000));

    let c_est_over_max_tps = UsageCounter::new(10, 10_001, 0, 0, 0)
        .unwrap()
        .with_estimated_latency_ms(Some(1000));
    assert_eq!((c_est_over_max_tps.est_speed_output_tokens, c_est_over_max_tps.est_speed_duration_ms), (0, 0));

    // estimated_latency_ms bounds
    assert_eq!(estimated_latency_ms(1000, 1000), None);
    assert_eq!(estimated_latency_ms(1000, 900), None);
    assert_eq!(estimated_latency_ms(1000, 1099), None);
    assert_eq!(estimated_latency_ms(1000, 1100), Some(100));
    assert_eq!(estimated_latency_ms(1000, 1000 + SPEED_ESTIMATE_MAX_DURATION_MS as i64), Some(SPEED_ESTIMATE_MAX_DURATION_MS));
    assert_eq!(estimated_latency_ms(1000, 1001 + SPEED_ESTIMATE_MAX_DURATION_MS as i64), None);
    assert_eq!(estimated_latency_ms(i64::MIN, 100), None);

    // add_counter sums all 4 speed fields
    let mut combined = UsageCounter::default();
    add_counter(&mut combined, &c_exact_ok);
    add_counter(&mut combined, &c_est_ok);
    assert_eq!(
        (combined.speed_output_tokens, combined.speed_generation_ms, combined.est_speed_output_tokens, combined.est_speed_duration_ms),
        (100, 100, 200, 1000)
    );
}

#[test]
fn proxy_codex_delta_extracts_exact_and_estimated_speed() {
    let fx = TestUsageSource::new("proxy-speed");
    let (ts_str, ts_ms) = (local_ts(2026, 10, 29, 12), local_ms(2026, 10, 29, 12));
    let proxy_db = fx.write_sqlite(
        "proxy.db",
        "CREATE TABLE usage_events (
            timestamp TEXT NOT NULL, timestamp_ms INTEGER NOT NULL,
            model TEXT NOT NULL, response_model TEXT NOT NULL,
            input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL,
            reasoning_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL,
            cache_creation_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL,
            latency_ms INTEGER NOT NULL DEFAULT 0, ttft_ms INTEGER,
            failed INTEGER NOT NULL DEFAULT 0, canceled INTEGER NOT NULL DEFAULT 0,
            source TEXT NOT NULL DEFAULT 'codex', executor_type TEXT NOT NULL DEFAULT 'CodexExecutor'
        );
        CREATE TABLE model_prices (model TEXT PRIMARY KEY, source_model_id TEXT NOT NULL, prompt_per_1m REAL NOT NULL, completion_per_1m REAL NOT NULL, cache_read_per_1m REAL NOT NULL, cache_creation_per_1m REAL NOT NULL);",
        |c| {
            // 1. Exact generation: latency=2500, ttft=500 -> gen=2000ms, output=400
            c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'gpt-5', '', 100, 400, 0, 0, 0, 500, 2500, 500, 0, 0, 'codex', 'CodexExecutor')", rusqlite::params![ts_str, ts_ms]).unwrap();
            // 2. Estimated (no TTFT): latency=3000, ttft=NULL, output=300
            c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'gpt-5', '', 100, 300, 0, 0, 0, 400, 3000, NULL, 0, 0, 'codex', 'CodexExecutor')", rusqlite::params![ts_str, ts_ms + 1]).unwrap();
            // 3. Buffered burst with TTFT (gen=50ms < 100ms): excluded from exact AND does not fall back to estimated
            c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'gpt-5', '', 100, 300, 0, 0, 0, 400, 1000, 950, 0, 0, 'codex', 'CodexExecutor')", rusqlite::params![ts_str, ts_ms + 2]).unwrap();
            // 4. ttft_ms=0 must fall back to estimated (not exact)
            c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'gpt-5', '', 100, 250, 0, 0, 0, 350, 2000, 0, 0, 0, 'codex', 'CodexExecutor')", rusqlite::params![ts_str, ts_ms + 3]).unwrap();
            // 5. latency_ms == ttft_ms (>0) must be excluded from both exact and estimated
            c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'gpt-5', '', 100, 250, 0, 0, 0, 350, 1500, 1500, 0, 0, 'codex', 'CodexExecutor')", rusqlite::params![ts_str, ts_ms + 4]).unwrap();
            // 6. Failed / canceled rows count tokens but never contribute to speed
            c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'gpt-5', '', 100, 260, 0, 0, 0, 360, 2000, 400, 1, 0, 'codex', 'CodexExecutor')", rusqlite::params![ts_str, ts_ms + 5]).unwrap();
            c.execute("INSERT INTO usage_events VALUES (?1, ?2, 'gpt-5', '', 100, 240, 0, 0, 0, 340, 2000, NULL, 0, 1, 'codex', 'CodexExecutor')", rusqlite::params![ts_str, ts_ms + 6]).unwrap();
        },
    );
    let tot = delta_total(&proxy_codex_delta(&proxy_db).unwrap());
    assert_eq!(tot.output_tokens, 2000);
    assert_eq!((tot.speed_output_tokens, tot.speed_generation_ms), (400, 2000));
    assert_eq!((tot.est_speed_output_tokens, tot.est_speed_duration_ms), (550, 5000));
}
