use super::{
    crypto::{
        decrypt_ranking_secret, encrypt_ranking_secret, generate_credential,
        load_or_create_ranking_key, redact_text,
    },
    protocol::{
        is_valid_webp, normalize_reporting_clients, parse_github_avatar_url, raster_avatar_type,
        BOARD_OVERALL, PERIOD_TODAY, REPORTING_CLIENT,
    },
    service::{normalize_server_id, RankingEngine, RankingRuntimeContext, SyncOptions},
    snapshot::{build_daily_report, normalize_pre_catalog_model, summarize_ranking_models},
    storage::{
        get_ranking_config, get_ranking_day_state, read_ranking_daily_snapshot,
        save_ranking_config, RankingModelAggregate, DEFAULT_RANKING_SERVICE_URL,
        RANKING_CONFIG_CONFLICT_ERR, RANKING_DAY_CONFLICT, RANKING_DAY_REGRESSION_HOLD,
        RANKING_DAY_SYNCED, RANKING_STATE_ACTIVE, RANKING_STATE_AUTH_INVALID,
        RANKING_STATE_NOT_JOINED, RANKING_STATE_PAUSED, RANKING_STATE_PENDING_OAUTH,
        RANKING_STATE_WITHDRAWN,
    },
    url::{validate_and_normalize_service_url, validate_authorize_url},
};
use chrono::{TimeZone, Utc};
use flate2::read::GzDecoder;
use http_body_util::{BodyExt, Full};
use hyper::{
    body::{Bytes, Incoming},
    service::service_fn,
    Method, Request, Response, StatusCode,
};
use hyper_util::rt::TokioIo;
use rusqlite::params;
use std::{
    io::Read,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use tokio::net::TcpListener;

fn temp_test_dir(prefix: &str) -> PathBuf {
    let mut suffix = [0u8; 6];
    let _ = getrandom::fill(&mut suffix);
    let hex: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("ecpa-ranking-{prefix}-{hex}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn url_validation_enforces_https_and_ssrf_guards() {
    assert_eq!(
        validate_and_normalize_service_url("").unwrap(),
        DEFAULT_RANKING_SERVICE_URL
    );
    assert_eq!(
        validate_and_normalize_service_url("https://ranking.router-for.ai/").unwrap(),
        "https://ranking.router-for.ai"
    );
    assert_eq!(
        validate_and_normalize_service_url("http://127.0.0.1:8787/").unwrap(),
        "http://127.0.0.1:8787"
    );
    assert_eq!(
        validate_and_normalize_service_url("http://192.168.1.10:8080").unwrap(),
        "http://192.168.1.10:8080"
    );

    assert!(validate_and_normalize_service_url("http://ranking.router-for.ai").is_ok()); // resolved at dial time
    assert!(validate_and_normalize_service_url("http://8.8.8.8:8080").is_err());
    assert!(validate_and_normalize_service_url("https://169.254.169.254").is_err());
    assert!(validate_and_normalize_service_url("https://user:pass@ranking.router-for.ai").is_err());
    assert!(validate_and_normalize_service_url("https://ranking.router-for.ai?x=1").is_err());
    assert!(validate_and_normalize_service_url("https://ranking.router-for.ai#frag").is_err());
    assert!(validate_and_normalize_service_url("ftp://ranking.router-for.ai").is_err());
    assert!(validate_and_normalize_service_url("https://ranking.router-for.ai\n").is_err());

    assert!(validate_authorize_url(
        "https://ranking.router-for.ai",
        "https://ranking.router-for.ai/oauth/github?state=abc"
    )
    .is_ok());
    assert!(validate_authorize_url(
        "https://ranking.router-for.ai",
        "https://evil.example.com/oauth/github"
    )
    .is_err());
}

#[test]
fn crypto_credential_generation_and_encryption_round_trip() {
    let dir = temp_test_dir("crypto");
    let key_path = dir.join("ranking.key");
    let key1 = load_or_create_ranking_key(&key_path).unwrap();
    let key2 = load_or_create_ranking_key(&key_path).unwrap();
    assert_eq!(key1, key2);

    let secret = generate_credential().unwrap();
    assert_eq!(secret.len(), 43);
    assert!(!secret.contains('='));

    let (ct, nonce) = encrypt_ranking_secret(&key1, &secret).unwrap();
    assert_ne!(ct, secret.as_bytes());
    let plain = decrypt_ranking_secret(&key1, &ct, &nonce).unwrap();
    assert_eq!(plain, secret);

    let leaked = format!("Authorization failed with token {secret} inside error");
    assert!(!redact_text(&leaked, &[&secret]).contains(&secret));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn snapshot_builder_normalizes_merges_and_produces_stable_digest() {
    assert_eq!(
        normalize_pre_catalog_model("anthropic/claude-sonnet-4-5").as_deref(),
        Some("claude-sonnet-4-5")
    );
    assert_eq!(
        normalize_pre_catalog_model("gemini-4-carbon-high").as_deref(),
        Some("gemini-4-carbon-high")
    );
    assert_eq!(normalize_pre_catalog_model("unknown"), None);
    assert_eq!(normalize_pre_catalog_model("   "), None);

    let aggs = vec![
        RankingModelAggregate {
            model: "openai/GPT-5".to_string(),
            total_tokens: 100, // intentionally lower than input+output to test invariant clamping
            input_tokens: 50,
            output_tokens: 80,
            cache_read_tokens: 40,
            cache_write_tokens: 20,
            reasoning_tokens: 90,
            request_count: 5,
            success_count: 4,
            ttft_sum_ms: 1200,
            ttft_samples: 4,
            latency_sum_ms: 4800,
            latency_samples: 4,
        },
        RankingModelAggregate {
            model: "gpt-5".to_string(),
            total_tokens: 500,
            input_tokens: 300,
            output_tokens: 200,
            cache_read_tokens: 100,
            cache_write_tokens: 0,
            reasoning_tokens: 50,
            request_count: 3,
            success_count: 3,
            ttft_sum_ms: 600,
            ttft_samples: 3,
            latency_sum_ms: 2100,
            latency_samples: 3,
        },
    ];

    let (sum_req, sum_tok, sum_models) = summarize_ranking_models(&aggs);
    assert_eq!(sum_models, 1);
    assert_eq!(sum_req, 8);

    let built_r1 = build_daily_report(&aggs, 1).unwrap();
    let built_r2 = build_daily_report(&aggs, 2).unwrap();
    assert_eq!(built_r1.payload.reporting_client, REPORTING_CLIENT);
    assert_eq!(built_r1.content_digest, built_r2.content_digest);
    assert_eq!(built_r1.payload.items.len(), 1);
    let item = &built_r1.payload.items[0];
    // Highest-token spelling wins.
    assert_eq!(item.model, "gpt-5");
    assert_eq!(item.input_tokens, "350"); // 50+300 = 350 >= cache(140+20)
    assert_eq!(item.output_tokens, "280"); // 80+200 = 280 >= reasoning(140)
    assert_eq!(item.total_tokens, "630"); // max(600, 350+280)
    assert_eq!(sum_tok, 630);
    assert_eq!(item.request_count, "8");
    assert_eq!(item.success_count, "7");
    assert_eq!(item.ttft_samples, "7");
    assert_eq!(item.ttft_avg_ms, Some(257.14));
}

#[test]
fn protocol_validators_check_avatars_clients_and_server_ids() {
    assert_eq!(
        normalize_server_id("550E8400-E29B-41D4-A716-446655440000").as_deref(),
        Some("550e8400-e29b-41d4-a716-446655440000")
    );
    assert_eq!(
        normalize_server_id("00000000-0000-0000-0000-000000000000"),
        None
    );
    assert_eq!(normalize_server_id("not-a-uuid"), None);

    let gh = parse_github_avatar_url("https://avatars.githubusercontent.com/u/12345?v=4").unwrap();
    assert_eq!(gh.user_id, "12345");
    assert_eq!(gh.version, "4");
    assert_eq!(
        gh.canonical_url(),
        "https://avatars.githubusercontent.com/u/12345?v=4"
    );
    assert!(parse_github_avatar_url("https://evil.example/u/12345").is_none());

    assert_eq!(
        normalize_reporting_clients(vec![
            "easy-cliproxyapi".to_string(),
            "oh-my-cpa".to_string(),
            "oh-my-cpa".to_string(),
            "INVALID!".to_string(),
            "keeper".to_string(),
        ]),
        vec!["easy-cliproxyapi", "oh-my-cpa", "keeper"]
    );

    // Minimal valid RIFF WEBP VP8L frame (size = 4 bytes payload).
    let mut webp = Vec::new();
    webp.extend_from_slice(b"RIFF");
    webp.extend_from_slice(&16u32.to_le_bytes()); // 4 ("WEBP") + 8 (chunk hdr) + 4 (payload)
    webp.extend_from_slice(b"WEBP");
    webp.extend_from_slice(b"VP8L");
    webp.extend_from_slice(&4u32.to_le_bytes());
    webp.extend_from_slice(&[0x2f, 0x00, 0x00, 0x00]);
    assert!(is_valid_webp(&webp));
    assert!(!is_valid_webp(b"not a webp"));

    // Minimal valid PNG header (16x16).
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    png.extend_from_slice(&13u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&16u32.to_be_bytes());
    png.extend_from_slice(&16u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0]);
    assert_eq!(raster_avatar_type(&png), Some("image/png"));
}

#[test]
fn snapshot_query_excludes_warmups_and_failed_timing_samples_and_respects_horizon() {
    let dir = temp_test_dir("snapshot-sql");
    crate::usage::initialize_usage_storage_at(&dir).unwrap();
    let conn = crate::usage::open_usage_database_at(&dir).unwrap();

    let day_ts = Utc
        .with_ymd_and_hms(2026, 12, 1, 10, 0, 0)
        .unwrap()
        .timestamp_millis();

    let insert_row = |key: &str,
                      model: &str,
                      failed: i64,
                      generate: i64,
                      latency_ms: i64,
                      ttft_ms: Option<i64>,
                      input: i64,
                      output: i64,
                      cache_read: i64,
                      total: i64| {
        conn.execute(
            r#"
            INSERT INTO usage_events (
                event_key, timestamp, timestamp_ms, local_hour, latency_ms, ttft_ms,
                failed, canceled, model, generate, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, reasoning_tokens, total_tokens, created_at
            ) VALUES (?1, '2026-12-01T10:00:00Z', ?2, '2026-12-01T10', ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9, ?10, 0, 0, ?11, '2026-12-01T10:00:00Z')
            "#,
            params![key, day_ts, latency_ms, ttft_ms, failed, model, generate, input, output, cache_read, total],
        )
        .unwrap();
    };

    // 1. Successful generation: included in counts + timing samples.
    insert_row("ok-gen", "claude-sonnet-4-5", 0, 1, 1200, Some(300), 1000, 500, 400, 1500);
    // 2. Failed request with real latency/TTFT: counted in requests, NOT in timing samples.
    insert_row("fail-gen", "claude-sonnet-4-5", 1, 1, 80, Some(40), 100, 0, 0, 100);
    // 3. Zero-token non-generation warmup: completely excluded.
    insert_row("warmup", "claude-sonnet-4-5", 0, 0, 50, Some(10), 0, 0, 0, 0);
    // 4. Non-generation event with cache tokens: counted in tokens/requests, NOT in timing samples.
    insert_row("cache-only", "claude-sonnet-4-5", 0, 0, 200, Some(50), 200, 0, 200, 200);

    let snap = read_ranking_daily_snapshot(&conn, "2026-12-01").unwrap();
    assert!(snap.is_detail_retained);
    assert_eq!(snap.source, "usage_events");
    assert_eq!(snap.models.len(), 1);
    let m = &snap.models[0];
    assert_eq!(m.request_count, 3);
    assert_eq!(m.success_count, 2);
    assert_eq!(m.total_tokens, 1800);
    assert_eq!(m.ttft_samples, 1);
    assert_eq!(m.ttft_sum_ms, 300);
    assert_eq!(m.latency_samples, 1);
    assert_eq!(m.latency_sum_ms, 1200);

    // Config optimistic concurrency check.
    let cfg = get_ranking_config(&conn).unwrap();
    assert_eq!(cfg.participation_state, RANKING_STATE_NOT_JOINED);
    let rev1 = save_ranking_config(&conn, cfg.clone(), 0, day_ts).unwrap();
    assert_eq!(rev1, 1);
    let conflict = save_ranking_config(&conn, cfg, 0, day_ts);
    assert_eq!(conflict.unwrap_err(), RANKING_CONFIG_CONFLICT_ERR);

    // Horizon pruning marks day as not retained.
    conn.execute(
        "INSERT INTO usage_metadata (key, value) VALUES (?1, ?2)",
        params![crate::usage::USAGE_RANKING_HORIZON_KEY, day_ts.to_string()],
    )
    .unwrap();
    let pruned = read_ranking_daily_snapshot(&conn, "2026-12-01").unwrap();
    assert!(!pruned.is_detail_retained);
    assert_eq!(pruned.source, "usage_detail_pruned");
    assert!(pruned.models.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Default)]
struct MockRankingServerState {
    register_complete_calls: AtomicUsize,
    leaderboard_calls: AtomicUsize,
    report_calls: AtomicUsize,
    force_conflict_rev: Mutex<Option<i64>>,
    force_unauthorized: Mutex<bool>,
    last_report_body: Mutex<String>,
    last_bearer: Mutex<String>,
}

async fn start_mock_ranking_server(
    state: Arc<MockRankingServerState>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let base_for_handler = base_url.clone();

    let handle = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let io = TokioIo::new(stream);
            let st = Arc::clone(&state);
            let base = base_for_handler.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let st = Arc::clone(&st);
                    let base = base.clone();
                    async move { handle_mock_req(req, st, base).await }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(io, svc)
                    .await;
            });
        }
    });
    (base_url, handle)
}

async fn handle_mock_req(
    req: Request<Incoming>,
    state: Arc<MockRankingServerState>,
    base_url: String,
) -> Result<Response<Full<Bytes>>, hyper::Error> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let headers = req.headers().clone();
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        *state.last_bearer.lock().unwrap() = auth.to_string();
    }
    let is_gzip = headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("gzip"));
    let body_bytes = req.into_body().collect().await?.to_bytes();
    let decoded_body = if is_gzip {
        let mut dec = GzDecoder::new(&body_bytes[..]);
        let mut s = String::new();
        dec.read_to_string(&mut s).unwrap();
        s
    } else {
        String::from_utf8_lossy(&body_bytes).to_string()
    };

    let json_resp = |status: StatusCode, body: String| {
        Response::builder()
            .status(status)
            .header("Content-Type", "application/json")
            .body(Full::new(Bytes::from(body)))
            .unwrap()
    };

    match (method, path.as_str()) {
        (Method::POST, "/v1/clients/register/start") => Ok(json_resp(
            StatusCode::OK,
            serde_json::json!({
                "request_id": "req-123",
                "authorize_url": format!("{base_url}/oauth/github?state=req-123"),
            })
            .to_string(),
        )),
        (Method::POST, "/v1/clients/register/complete") => {
            let n = state.register_complete_calls.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                return Ok(Response::builder()
                    .status(StatusCode::ACCEPTED)
                    .header("Retry-After", "3")
                    .body(Full::new(Bytes::new()))
                    .unwrap());
            }
            Ok(json_resp(
                StatusCode::CREATED,
                serde_json::json!({
                    "client_id": "42",
                    "display_name": "ecpa-tester",
                    "avatar_id": "7",
                    "avatar_url": "https://avatars.githubusercontent.com/u/12345?v=4",
                })
                .to_string(),
            ))
        }
        (Method::GET, "/v1/leaderboards/overall/today") => {
            state.leaderboard_calls.fetch_add(1, Ordering::SeqCst);
            if headers
                .get("if-none-match")
                .and_then(|v| v.to_str().ok())
                == Some("\"etag-v1\"")
            {
                return Ok(Response::builder()
                    .status(StatusCode::NOT_MODIFIED)
                    .header("ETag", "\"etag-v1\"")
                    .body(Full::new(Bytes::new()))
                    .unwrap());
            }
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/json")
                .header("ETag", "\"etag-v1\"")
                .body(Full::new(Bytes::from(
                    serde_json::json!({
                        "board": "overall",
                        "period": "today",
                        "start": "2026-12-01",
                        "end": "2026-12-02",
                        "generated_at": "2026-12-01T10:30:00Z",
                        "entries": [{
                            "rank": 1,
                            "client_id": "42",
                            "display_name": "ecpa-tester",
                            "avatar_id": "7",
                            "avatar_url": "https://avatars.githubusercontent.com/u/12345?v=4",
                            "reporting_clients": ["easy-cliproxyapi"],
                            "metric": "91.25",
                            "details": {
                                "total_tokens": "150000",
                                "request_count": "12",
                                "success_rate": "100.00",
                                "cache_read_rate": "45.00",
                                "ttft_mean_ms": "320.00",
                                "latency_mean_ms": "1250.00"
                            }
                        }]
                    })
                    .to_string(),
                )))
                .unwrap())
        }
        (Method::PUT, p) if p.starts_with("/v1/clients/report/") => {
            state.report_calls.fetch_add(1, Ordering::SeqCst);
            *state.last_report_body.lock().unwrap() = decoded_body.clone();
            if *state.force_unauthorized.lock().unwrap() {
                return Ok(json_resp(
                    StatusCode::UNAUTHORIZED,
                    serde_json::json!({
                        "error": { "code": "invalid_credential", "message": "bad bearer" }
                    })
                    .to_string(),
                ));
            }
            if let Some(conflict_rev) = state.force_conflict_rev.lock().unwrap().take() {
                return Ok(json_resp(
                    StatusCode::CONFLICT,
                    serde_json::json!({
                        "error": { "code": "revision_conflict", "message": "stale revision" },
                        "revision": conflict_rev.to_string()
                    })
                    .to_string(),
                ));
            }
            let parsed: serde_json::Value = serde_json::from_str(&decoded_body).unwrap();
            let rev = parsed["revision"].as_str().unwrap_or("1");
            Ok(json_resp(
                StatusCode::OK,
                serde_json::json!({ "revision": rev }).to_string(),
            ))
        }
        (Method::POST, "/v1/clients/withdraw") => Ok(Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Full::new(Bytes::new()))
            .unwrap()),
        _ => Ok(json_resp(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": { "code": "not_found", "message": "not found" } })
                .to_string(),
        )),
    }
}

#[tokio::test]
async fn end_to_end_ranking_registration_sync_conflict_regression_and_withdraw() {
    let server_state = Arc::new(MockRankingServerState::default());
    let (base_url, server_handle) = start_mock_ranking_server(Arc::clone(&server_state)).await;

    let dir = temp_test_dir("e2e");
    let db_root = dir.join("usage-records");
    let key_path = dir.join("ranking.key");
    let server_id = "550e8400-e29b-41d4-a716-446655440000".to_string();
    let fixed_now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();

    let engine = RankingEngine::with_test_hooks(
        None,
        Some(Arc::new(move || fixed_now)),
        Some(Arc::new({
            let sid = server_id.clone();
            move || Ok(sid.clone())
        })),
    );
    let ctx = RankingRuntimeContext {
        db_root: db_root.clone(),
        key_path,
        service_url: base_url.clone(),
        proxy_url: None,
        ingest_active: true,
        target: None,
        local_config: None,
    };

    // Seed one usage event on UTC today (2026-12-01).
    crate::usage::initialize_usage_storage_at(&db_root).unwrap();
    {
        let conn = crate::usage::open_usage_database_at(&db_root).unwrap();
        conn.execute(
            r#"
            INSERT INTO usage_events (
                event_key, timestamp, timestamp_ms, local_hour, latency_ms, ttft_ms,
                failed, canceled, model, generate, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, reasoning_tokens, total_tokens, created_at
            ) VALUES ('ev-1', '2026-12-01T11:00:00Z', ?1, '2026-12-01T11', 1000, 250, 0, 0, 'claude-sonnet-4-5', 1, 1000, 500, 400, 0, 0, 1500, '2026-12-01T11:00:00Z')
            "#,
            params![fixed_now.timestamp_millis() - 3_600_000],
        )
        .unwrap();
    }

    // 1. Start registration -> pending_oauth.
    let status = engine.start_registration(&ctx).await.unwrap();
    assert_eq!(status.participation_state, RANKING_STATE_PENDING_OAUTH);
    assert!(status.has_credential);
    assert!(status.pending_oauth.is_some());

    // 2. First poll -> 202 pending with Retry-After=3.
    let poll1 = engine.complete_registration(&ctx).await.unwrap();
    assert_eq!(poll1.outcome, "pending");
    assert_eq!(poll1.retry_after_seconds, 3);

    // 3. Second poll -> 201 completed, seat starts paused with scheduled upload disabled by default.
    let poll2 = engine.complete_registration(&ctx).await.unwrap();
    assert_eq!(poll2.outcome, "completed");
    assert!(poll2.created);
    assert_eq!(poll2.status.participation_state, RANKING_STATE_PAUSED);
    assert!(!poll2.status.reporting_enabled);
    assert_eq!(poll2.status.sync_interval_seconds, 120);
    assert_eq!(poll2.status.client_id, "42");
    assert_eq!(poll2.status.display_name, "ecpa-tester");

    // 3b. Automatic background sync must skip while scheduled upload is off.
    let auto_skipped = engine
        .sync_now(&ctx, SyncOptions::default())
        .await
        .unwrap();
    assert!(auto_skipped.synced_days.is_empty());
    assert_eq!(server_state.report_calls.load(Ordering::SeqCst), 0);

    // 4. Leaderboard fetch caches & handles 304 on forced revalidation.
    let lb1 = engine
        .get_leaderboard(&ctx, Some(BOARD_OVERALL), Some(PERIOD_TODAY), false)
        .await
        .unwrap();
    assert_eq!(lb1.entries.len(), 1);
    assert_eq!(lb1.my_client_id, "42");
    assert!(lb1.my_entry.is_some());
    assert_eq!(server_state.leaderboard_calls.load(Ordering::SeqCst), 1);

    let lb2 = engine
        .get_leaderboard(&ctx, Some(BOARD_OVERALL), Some(PERIOD_TODAY), true)
        .await
        .unwrap();
    assert_eq!(lb2.entries.len(), 1);
    assert_eq!(server_state.leaderboard_calls.load(Ordering::SeqCst), 2);

    // 5. Manual sync works even while scheduled upload is off, and preserves paused state.
    let sync1 = engine
        .sync_now(
            &ctx,
            SyncOptions {
                manual: true,
                force_conflict_override: false,
                target_day: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(sync1.synced_days, vec!["2026-12-01"]);
    assert_eq!(sync1.status.participation_state, RANKING_STATE_PAUSED);
    assert!(!sync1.status.reporting_enabled);
    assert_eq!(sync1.status.today.status, RANKING_DAY_SYNCED);
    assert_eq!(sync1.status.today.committed_revision, 1);
    assert!(server_state
        .last_report_body
        .lock()
        .unwrap()
        .contains(REPORTING_CLIENT));

    // Custom sync interval can be configured even before enabling scheduled upload; invalid bounds are rejected.
    let too_low = engine
        .update_settings(&ctx, None, Some(15), Some(sync1.status.config_revision))
        .await;
    assert_eq!(too_low.unwrap_err().code, "invalid_parameter");
    let too_high = engine
        .update_settings(&ctx, None, Some(100_000), Some(sync1.status.config_revision))
        .await;
    assert_eq!(too_high.unwrap_err().code, "invalid_parameter");

    let fast_interval = engine
        .update_settings(&ctx, None, Some(45), Some(sync1.status.config_revision))
        .await
        .unwrap();
    assert_eq!(fast_interval.sync_interval_seconds, 45);
    assert_eq!(engine.sync_interval_for(&ctx).as_secs(), 45);

    let custom_interval = engine
        .update_settings(&ctx, None, Some(900), Some(fast_interval.config_revision))
        .await
        .unwrap();
    assert_eq!(custom_interval.sync_interval_seconds, 900);
    assert_eq!(custom_interval.participation_state, RANKING_STATE_PAUSED);
    assert_eq!(engine.sync_interval_for(&ctx).as_secs(), 900);

    // User opts in to scheduled upload -> transitions to active and keeps custom interval.
    let enabled = engine
        .update_settings(&ctx, Some(true), None, Some(custom_interval.config_revision))
        .await
        .unwrap();
    assert_eq!(enabled.participation_state, RANKING_STATE_ACTIVE);
    assert!(enabled.reporting_enabled);
    assert_eq!(enabled.sync_interval_seconds, 900);

    let sync2 = engine
        .sync_now(
            &ctx,
            SyncOptions {
                manual: true,
                force_conflict_override: false,
                target_day: None,
            },
        )
        .await
        .unwrap();
    assert!(sync2.synced_days.is_empty());
    assert_eq!(server_state.report_calls.load(Ordering::SeqCst), 1);

    // 6. Simulate 409 revision_conflict -> conflict hold -> explicit force override advances past remote rev 5.
    {
        let conn = crate::usage::open_usage_database_at(&db_root).unwrap();
        conn.execute(
            r#"
            INSERT INTO usage_events (
                event_key, timestamp, timestamp_ms, local_hour, latency_ms, ttft_ms,
                failed, canceled, model, generate, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, reasoning_tokens, total_tokens, created_at
            ) VALUES ('ev-2', '2026-12-01T11:30:00Z', ?1, '2026-12-01T11', 900, 200, 0, 0, 'claude-sonnet-4-5', 1, 2000, 1000, 500, 0, 0, 3000, '2026-12-01T11:30:00Z')
            "#,
            params![fixed_now.timestamp_millis() - 1_800_000],
        )
        .unwrap();
    }
    *server_state.force_conflict_rev.lock().unwrap() = Some(5);
    let conflict_res = engine
        .sync_now(
            &ctx,
            SyncOptions {
                manual: true,
                force_conflict_override: false,
                target_day: Some("2026-12-01".to_string()),
            },
        )
        .await;
    assert_eq!(conflict_res.unwrap_err().code, "revision_conflict");
    {
        let conn = crate::usage::open_usage_database_at(&db_root).unwrap();
        let day = get_ranking_day_state(&conn, "2026-12-01").unwrap().unwrap();
        assert_eq!(day.last_status, RANKING_DAY_CONFLICT);
        assert_eq!(day.remote_conflict_revision, Some(5));
    }

    let forced = engine
        .sync_now(
            &ctx,
            SyncOptions {
                manual: true,
                force_conflict_override: true,
                target_day: Some("2026-12-01".to_string()),
            },
        )
        .await
        .unwrap();
    assert_eq!(forced.status.today.status, RANKING_DAY_SYNCED);
    assert_eq!(forced.status.today.committed_revision, 6);

    // 7. Regression guard: deleting an event causes local totals < committed -> regression_hold.
    {
        let conn = crate::usage::open_usage_database_at(&db_root).unwrap();
        conn.execute("DELETE FROM usage_events WHERE event_key = 'ev-2'", [])
            .unwrap();
    }
    let reg = engine
        .sync_now(
            &ctx,
            SyncOptions {
                manual: true,
                force_conflict_override: false,
                target_day: Some("2026-12-01".to_string()),
            },
        )
        .await
        .unwrap();
    assert_eq!(reg.status.today.status, RANKING_DAY_REGRESSION_HOLD);

    // 8. Reset while active is rejected; pause -> allowed, or withdraw -> allowed.
    assert_eq!(
        engine.reset_local(&ctx).await.unwrap_err().code,
        "ranking_reset_while_active"
    );
    let paused = engine
        .update_settings(&ctx, Some(false), None, Some(reg.status.config_revision))
        .await
        .unwrap();
    assert_eq!(paused.participation_state, RANKING_STATE_PAUSED);
    let resumed = engine
        .update_settings(&ctx, Some(true), Some(1800), Some(paused.config_revision))
        .await
        .unwrap();
    assert_eq!(resumed.participation_state, RANKING_STATE_ACTIVE);
    assert_eq!(resumed.sync_interval_seconds, 1800);

    // 9. Unauthorized on PUT halts seat to auth_invalid; withdraw & reset clean up.
    *server_state.force_unauthorized.lock().unwrap() = true;
    let unauth = engine
        .sync_now(
            &ctx,
            SyncOptions {
                manual: true,
                force_conflict_override: true,
                target_day: Some("2026-12-01".to_string()),
            },
        )
        .await;
    assert_eq!(unauth.unwrap_err().code, "invalid_credential");
    assert_eq!(
        engine.get_status(&ctx).await.unwrap().participation_state,
        RANKING_STATE_AUTH_INVALID
    );

    *server_state.force_unauthorized.lock().unwrap() = false;
    let withdrawn = engine.withdraw(&ctx).await.unwrap();
    assert_eq!(withdrawn.participation_state, RANKING_STATE_WITHDRAWN);
    assert!(withdrawn.has_credential);

    let reset = engine.reset_local(&ctx).await.unwrap();
    assert_eq!(reset.participation_state, RANKING_STATE_NOT_JOINED);
    assert!(!reset.has_credential);
    assert_eq!(reset.sync_interval_seconds, 120);

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ensure_ranking_tables_migrates_legacy_config_without_sync_interval() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE usage_ranking_config (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            service_url TEXT NOT NULL DEFAULT 'https://ranking.router-for.ai',
            reporting_enabled INTEGER NOT NULL DEFAULT 0,
            participation_state TEXT NOT NULL DEFAULT 'paused',
            credential_ciphertext BLOB,
            credential_nonce BLOB,
            bound_server_id TEXT NOT NULL DEFAULT '',
            client_id TEXT NOT NULL DEFAULT '1',
            display_name TEXT NOT NULL DEFAULT 'legacy',
            avatar_id TEXT NOT NULL DEFAULT '1',
            avatar_url TEXT NOT NULL DEFAULT '',
            pending_request_id TEXT NOT NULL DEFAULT '',
            pending_authorize_url TEXT NOT NULL DEFAULT '',
            pending_started_at_ms INTEGER,
            pending_expires_at_ms INTEGER,
            last_sync_at_ms INTEGER,
            last_error_code TEXT NOT NULL DEFAULT '',
            last_error_message TEXT NOT NULL DEFAULT '',
            last_error_at_ms INTEGER,
            config_revision INTEGER NOT NULL DEFAULT 1,
            updated_at_ms INTEGER NOT NULL DEFAULT 1
        );
        INSERT INTO usage_ranking_config (id, updated_at_ms) VALUES (1, 1);
        "#,
    )
    .unwrap();
    crate::ranking::storage::ensure_ranking_tables(&conn).unwrap();
    let cfg = get_ranking_config(&conn).unwrap();
    assert_eq!(cfg.sync_interval_seconds, 120);
}
