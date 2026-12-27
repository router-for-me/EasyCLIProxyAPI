use super::*;
use std::io::{BufRead, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+yXxQAAAAASUVORK5CYII=";
const KEY: &str = "internal-test-key";

fn models() -> Vec<AcpModel> {
    model_list(&fake_session())
}
fn fake_session() -> Value {
    json!({"sessionId":"isolated-session","models":{"currentModelId":"other","availableModels":[
        {"modelId":"test-model","name":"Test model"},
        {"modelId":"test-model-low","name":"Test model (High)"},
        {"modelId":"test-model-medium"},
        {"modelId":"test-model-high","name":"Test model (Low)"},
        {"modelId":"test-model-xhigh"},
        {"modelId":"plain-model"},
        {"modelId":"gemini-4-argon-high","name":"Gemini 4 Argon"},
        {"modelId":"gemini-4-argon-max"}
    ]}})
}
fn request(stream: bool) -> Value {
    json!({"model":"acp/test-model","messages":[{"role":"user","content":"ping"}],"stream":stream})
}
fn image_part() -> Value {
    json!({"type":"image_url","image_url":{"url":format!("data:image/png;base64,{PNG}")}})
}
fn http_client(timeout_secs: u64) -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .unwrap()
}
fn with_fields(mut base: Value, extra: Value) -> Value {
    base.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    base
}

fn chat_stream(body: &str, finish: &str) -> Vec<Value> {
    let mut chunks = Vec::new();
    let mut done = false;
    for frame in body.split("\n\n").filter(|f| !f.trim().is_empty()) {
        assert!(!done, "SSE data after [DONE]: {body}");
        let data = frame.strip_prefix("data: ").expect("Chat SSE data frame");
        if data == "[DONE]" {
            done = true;
            continue;
        }
        let chunk: Value = serde_json::from_str(data).expect("valid Chat chunk JSON");
        assert_eq!(chunk["object"], "chat.completion.chunk");
        assert!(chunk["id"].is_string() && chunk["model"].is_string() && chunk["created"].is_u64());
        assert_eq!(chunk["choices"].as_array().unwrap().len(), 1);
        assert_eq!(chunk["choices"][0]["index"], 0);
        assert!(chunk["choices"][0]["delta"].is_object());
        if let Some(first) = chunks.first() {
            let first: &Value = first;
            assert_eq!(
                (&chunk["id"], &chunk["model"], &chunk["created"]),
                (&first["id"], &first["model"], &first["created"])
            );
        }
        chunks.push(chunk);
    }
    assert!(done, "missing [DONE]: {body}");
    assert_eq!(chunks[0]["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(chunks.last().unwrap()["choices"][0]["finish_reason"], finish);
    assert!(chunks[..chunks.len() - 1]
        .iter()
        .all(|c| c["choices"][0]["finish_reason"].is_null()));
    chunks
}

fn native_frames(body: &str) -> Vec<Value> {
    let mut frames = Vec::new();
    for frame in body.split("\n\n").filter(|f| !f.is_empty()) {
        let (name, data) = frame.split_once("\ndata: ").unwrap();
        let event: Value = serde_json::from_str(data).unwrap();
        assert_eq!(name.strip_prefix("event: ").unwrap(), event["type"]);
        assert_eq!(event["sequence_number"], frames.len() + 1);
        frames.push(event);
    }
    frames
}

fn bridge_fixture() -> (ecpa_core::runtime::AppHandle, PathBuf) {
    let app = ecpa_core::runtime::AppHandle::mock();
    let state = AcpState::default();
    state.request_pool.set_settings(PoolSettings {
        queue_wait_ms: 0,
        ..Default::default()
    });
    app.manage(state);
    let directory = ecpa_core::unique_test_temp_path("acp-enablement");
    prepare_profile(&directory).unwrap();
    mark_session(app.state::<AcpState>().inner(), &fake_session(), &directory).unwrap();
    (app, directory)
}

fn add_pool_account(root: &Path, label: &str, email: &str) -> String {
    let mut pending = accounts::PendingAccount::new_isolated(root, label, false).unwrap();
    let token = accounts::isolated_token(&pending.directory().unwrap());
    std::fs::create_dir_all(token.parent().unwrap()).unwrap();
    ecpa_core::write_codex_private_file(&token, b"synthetic-token").unwrap();
    pending
        .commit_replacing(Some(email.into()), None, false)
        .unwrap();
    pending.id.clone()
}

struct TestServer {
    app: ecpa_core::runtime::AppHandle,
    dir: PathBuf,
    base: String,
    http: reqwest::Client,
    stop: CancellationToken,
    handle: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start(cli: &str, policy: PromptProfile, spawn: SpawnClient) -> Self {
        let (app, dir) = bridge_fixture();
        Self::from_fixture(app, dir, cli, policy, spawn).await
    }

    async fn from_fixture(
        app: ecpa_core::runtime::AppHandle,
        dir: PathBuf,
        cli: &str,
        policy: PromptProfile,
        spawn: SpawnClient,
    ) -> Self {
        app.manage(ecpa_core::GuiConfigState::new(ecpa_core::GuiConfigFile::default()));
        {
            let state = app.state::<AcpState>();
            let mut status = state.status.lock().unwrap();
            status.models = models();
            status.authenticated = true;
            status.upstream_enabled = true;
            status.executable = Some(cli.into());
            status.profile = dir.to_string_lossy().into_owned();
            status.active_account = "default".into();
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stop = CancellationToken::new();
        let handle = tokio::spawn(serve(
            app.handle().clone(),
            listener,
            KEY.into(),
            stop.clone(),
            policy,
            spawn,
        ));
        Self {
            app,
            dir,
            base,
            http: http_client(10),
            stop,
            handle,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn post(&self, path: &str, body: &Value) -> reqwest::RequestBuilder {
        self.http
            .post(self.url(path))
            .bearer_auth(KEY)
            .json(body)
    }

    async fn post_json(&self, path: &str, body: &Value) -> Value {
        self.post(path, body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn post_text(&self, path: &str, body: &Value) -> String {
        self.post(path, body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap()
    }

    async fn wait_idle(&self) {
        let state = self.app.state::<AcpState>();
        tokio::time::timeout(Duration::from_secs(5), async {
            while state.request_pool.active_count() > 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("pool slots did not drain in time");
    }

    async fn shutdown(self) {
        self.app.state::<AcpState>().agents.clear();
        self.stop.cancel();
        self.handle.await.unwrap();
        let _ = std::fs::remove_dir_all(self.dir);
    }
}

fn native_request(client: &reqwest::Client, url: &str, input: Value) -> reqwest::RequestBuilder {
    client.post(url).bearer_auth(KEY).json(&input)
}

#[test]
fn streaming_backpressure_preserves_chunks_and_can_be_cancelled() {
    for cancel_wait in [false, true] {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        sender.try_send(Ok("queued".into())).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let events = CompletionStream {
            sender,
            cancel: cancel.clone(),
            id: "test".into(),
            model: "test".into(),
            created: 1,
            started: false,
            native: false,
            previous: None,
            sequence: 0,
            text_started: false,
        };
        let worker = std::thread::spawn(move || events.send(Ok("next".into())));
        if cancel_wait {
            cancel.store(true, Ordering::Release);
            assert!(worker.join().unwrap().is_err());
        } else {
            assert_eq!(receiver.blocking_recv().unwrap().unwrap(), "queued");
            assert!(worker.join().unwrap().is_ok());
            assert_eq!(receiver.blocking_recv().unwrap().unwrap(), "next");
            assert!(!cancel.load(Ordering::Acquire));
        }
    }
}

#[test]
fn stalled_stream_releases_the_writer_even_when_receiver_stays_open() {
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    sender.try_send(Ok("queued".into())).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let events = CompletionStream {
        sender,
        cancel: cancel.clone(),
        id: "test".into(),
        model: "test".into(),
        created: 1,
        started: true,
        native: true,
        previous: None,
        sequence: 1,
        text_started: true,
    };
    let (finished, done) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ = finished
            .send(events.send_with_stall_limit(Ok("next".into()), Duration::from_millis(50)));
    });
    let result = done.recv_timeout(Duration::from_secs(2));
    let cancelled = cancel.swap(true, Ordering::AcqRel);
    worker.join().unwrap();
    assert!(result.unwrap().unwrap_err().contains("stopped reading") && cancelled);
    assert_eq!(receiver.try_recv().unwrap().unwrap(), "queued");
    assert!(receiver.try_recv().is_err());
}

#[test]
fn fresh_and_existing_login_profiles_default_to_off() {
    let directory = ecpa_core::unique_test_temp_path("acp-default-off");
    assert!(!upstream_enabled(&directory).unwrap());
    prepare_profile(&directory).unwrap();
    std::fs::write(selected_path(&directory), br#""test-model""#).unwrap();
    assert!(!upstream_enabled(&directory).unwrap());
    assert!(!AcpState::default().snapshot().unwrap().upstream_enabled);
    assert!(!settings_path(&directory).exists());
    std::fs::write(settings_path(&directory), br#"{"port":12345}"#).unwrap();
    assert!(!upstream_enabled(&directory).unwrap());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn successful_login_refresh_relogin_and_account_switch_do_not_enable_api() {
    let directory = ecpa_core::unique_test_temp_path("acp-connect-off");
    prepare_profile(&directory).unwrap();
    let (state, cancel) = (AcpState::default(), Arc::new(AtomicBool::new(false)));
    for (login, relogin) in [(true, false), (false, false), (true, true)] {
        let mut client = spawn_fake(Path::new("unused"), &directory, "").unwrap();
        connect_session(&state, &directory, login, relogin, &cancel, &mut client).unwrap();
        let status = state.snapshot().unwrap();
        assert!(status.authenticated && !status.models.is_empty() && !status.upstream_enabled);
        assert!(state.bridge.lock().unwrap().is_none() && !upstream_enabled(&directory).unwrap());
    }
    accounts::set_active_email(&directory, Some("first@example.test".into())).unwrap();
    let mut pending = accounts::PendingAccount::new(&directory, "Second").unwrap();
    pending.commit(Some("second@example.test".into())).unwrap();
    let account = accounts::active(&directory).unwrap();
    assert_ne!(account, directory);
    save_settings(&account, &Settings { enabled: true, ..Default::default() }).unwrap();
    let mut client = spawn_fake(Path::new("unused"), &account, "").unwrap();
    connect_session(&state, &directory, false, false, &cancel, &mut client).unwrap();
    let st = state.snapshot().unwrap();
    assert!(st.authenticated && !st.upstream_enabled && !upstream_enabled(&directory).unwrap());
    assert_eq!(accounts::read(&directory).unwrap().active, pending.id);
    accounts::select(&directory, "default").unwrap();
    let mut client = spawn_fake(Path::new("unused"), &directory, "").unwrap();
    connect_session(&state, &directory, false, false, &cancel, &mut client).unwrap();
    assert!(state.bridge.lock().unwrap().is_none() && !settings_path(&directory).exists());
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn disable_persists_off_removes_both_schemas_and_stops_the_listener() {
    for v8 in [false, true] {
        let (app, directory) = bridge_fixture();
        let config = directory.join("config.yaml");
        let original = if v8 {
            "config-version: 8\napi-keys:\n  openai-compatibility:\n    - name: other\n      base-url: https://example.test\n"
        } else {
            "openai-compatibility:\n  - name: other\n    base-url: https://example.test\n"
        };
        std::fs::write(&config, original).unwrap();
        assert!(set_enabled(app.handle(), &directory, &config, true, false).await.unwrap().upstream_enabled);
        assert!(read_settings(&directory).unwrap().enabled);
        let state = app.state::<AcpState>();
        let stop = state.bridge.lock().unwrap().as_ref().unwrap().stop.clone();
        let port = read_settings(&directory).unwrap().port;
        let disabled = set_enabled(app.handle(), &directory, &config, false, false).await.unwrap();
        assert!(!disabled.upstream_enabled && disabled.upstream_url.is_none() && !disabled.busy);
        assert!(!read_settings(&directory).unwrap().enabled && read_settings(&directory).unwrap().port == port);
        assert!(state.bridge.lock().unwrap().is_none() && stop.is_cancelled());
        let mut client = spawn_fake(Path::new("unused"), &directory, "").unwrap();
        connect_session(state.inner(), &directory, false, false, &Arc::new(AtomicBool::new(false)), &mut client).unwrap();
        assert!(!state.snapshot().unwrap().upstream_enabled && state.bridge.lock().unwrap().is_none());
        let actual: serde_norway::Value = serde_norway::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        assert_eq!(actual, serde_norway::from_str::<serde_norway::Value>(original).unwrap());
        let settings_before = std::fs::metadata(settings_path(&directory)).unwrap().modified().unwrap();
        let config_before = std::fs::metadata(&config).unwrap().modified().unwrap();
        set_enabled(app.handle(), &directory, &config, false, false).await.unwrap();
        assert_eq!(settings_before, std::fs::metadata(settings_path(&directory)).unwrap().modified().unwrap());
        assert_eq!(config_before, std::fs::metadata(&config).unwrap().modified().unwrap());
        tokio::time::timeout(Duration::from_secs(2), async {
            while tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await.is_err() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[tokio::test]
async fn disable_is_safe_without_config_runtime_or_provider() {
    let (app, directory) = bridge_fixture();
    let config = directory.join("config.yaml");
    for content in [None, Some("unrelated: true\n"), Some("openai-compatibility: []\n")] {
        if let Some(content) = content {
            std::fs::write(&config, content).unwrap();
        }
        for _ in 0..2 {
            set_enabled(app.handle(), &directory, &config, false, false).await.unwrap();
            assert!(!upstream_enabled(&directory).unwrap());
        }
        assert_eq!(std::fs::read_to_string(&config).ok().as_deref(), content);
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn disable_succeeds_after_the_kernel_configuration_is_deleted() {
    let (app, directory) = bridge_fixture();
    let config = directory.join("config.yaml");
    std::fs::write(&config, "openai-compatibility: []\n").unwrap();
    set_enabled(app.handle(), &directory, &config, true, false).await.unwrap();
    std::fs::remove_file(&config).unwrap();
    set_enabled(app.handle(), &directory, &config, false, false).await.unwrap();
    assert!(!upstream_enabled(&directory).unwrap() && app.state::<AcpState>().bridge.lock().unwrap().is_none() && !config.exists());
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn failed_provider_cleanup_cannot_leave_enabled_intent_or_a_live_runtime() {
    for invalid in ["openai-compatibility: not-a-list\n", "[invalid yaml"] {
        let (app, directory) = bridge_fixture();
        let config = directory.join("config.yaml");
        std::fs::write(&config, "openai-compatibility: []\n").unwrap();
        set_enabled(app.handle(), &directory, &config, true, false).await.unwrap();
        let state = app.state::<AcpState>();
        let stop = state.bridge.lock().unwrap().as_ref().unwrap().stop.clone();
        std::fs::write(&config, invalid).unwrap();
        let error = set_enabled(app.handle(), &directory, &config, false, false).await.err().unwrap();
        assert!(error.contains("access is off, but provider cleanup failed"), "{error}");
        let snap = state.snapshot().unwrap();
        assert!(!upstream_enabled(&directory).unwrap() && !snap.upstream_enabled && snap.upstream_url.is_none() && !snap.busy);
        assert!(state.bridge.lock().unwrap().is_none() && stop.is_cancelled());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), invalid);
        sync_models(state.inner()).unwrap();
        restore_if_enabled(&directory, || async { panic!("disabled access must not be restored") }).await.unwrap();
        assert!(!set_enabled(app.handle(), &directory, &config, true, true).await.unwrap().upstream_enabled);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[tokio::test]
async fn failed_enable_registration_does_not_persist_enabled() {
    for content in [None, Some("openai-compatibility: not-a-list\n")] {
        let (app, directory) = bridge_fixture();
        let config = directory.join("config.yaml");
        if let Some(content) = content {
            std::fs::write(&config, content).unwrap();
        }
        assert!(set_enabled(app.handle(), &directory, &config, true, false).await.is_err());
        let state = app.state::<AcpState>();
        let snap = state.snapshot().unwrap();
        assert!(!upstream_enabled(&directory).unwrap() && !snap.upstream_enabled && !snap.busy && state.bridge.lock().unwrap().is_none());
        assert_eq!(std::fs::read_to_string(&config).ok().as_deref(), content);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[tokio::test]
async fn failed_disable_persistence_leaves_the_previous_state_intact() {
    let (app, directory) = bridge_fixture();
    let config = directory.join("config.yaml");
    std::fs::write(&config, "openai-compatibility: []\n").unwrap();
    set_enabled(app.handle(), &directory, &config, true, false).await.unwrap();
    let previous = std::fs::read(&config).unwrap();
    let state = app.state::<AcpState>();
    let stop = state.bridge.lock().unwrap().as_ref().unwrap().stop.clone();
    std::fs::create_dir(directory.join("bridge.json.tmp")).unwrap();
    assert!(set_enabled(app.handle(), &directory, &config, false, false).await.is_err());
    let snap = state.snapshot().unwrap();
    assert!(upstream_enabled(&directory).unwrap() && snap.upstream_enabled && !snap.busy);
    assert!(state.bridge.lock().unwrap().is_some() && !stop.is_cancelled() && std::fs::read(&config).unwrap() == previous);
    std::fs::remove_dir(directory.join("bridge.json.tmp")).unwrap();
    set_enabled(app.handle(), &directory, &config, false, false).await.unwrap();
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn failed_enable_persistence_rolls_back_provider_registration() {
    let (app, directory) = bridge_fixture();
    let config = directory.join("config.yaml");
    std::fs::write(&config, "openai-compatibility: []\n").unwrap();
    std::fs::create_dir(directory.join("bridge.json.tmp")).unwrap();
    assert!(set_enabled(app.handle(), &directory, &config, true, false).await.is_err());
    assert!(!upstream_enabled(&directory).unwrap() && app.state::<AcpState>().bridge.lock().unwrap().is_none());
    assert!(!std::fs::read_to_string(&config).unwrap().contains(PROVIDER));
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn restore_only_runs_for_explicit_saved_enablement() {
    let directory = ecpa_core::unique_test_temp_path("acp-restore-off");
    restore_if_enabled(&directory, || async { panic!("fresh profile must not reconnect") }).await.unwrap();
    save_settings(&directory, &Settings { enabled: false, port: 12345, ..Default::default() }).unwrap();
    restore_if_enabled(&directory, || async { panic!("disabled profile must not reconnect") }).await.unwrap();
    save_settings(&directory, &Settings { enabled: true, port: 12345, ..Default::default() }).unwrap();
    let mut restored = false;
    restore_if_enabled(&directory, || async { restored = true; Ok(()) }).await.unwrap();
    assert!(restored && upstream_enabled(&directory).unwrap());
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn disable_wins_over_a_restore_that_already_started_connecting() {
    let (app, directory) = bridge_fixture();
    let config = directory.join("config.yaml");
    std::fs::write(&config, "openai-compatibility: []\n").unwrap();
    save_settings(&directory, &Settings { enabled: true, ..Default::default() }).unwrap();
    restore_if_enabled(&directory, || async {
        set_enabled(app.handle(), &directory, &config, false, false).await?;
        assert!(!set_enabled(app.handle(), &directory, &config, true, true).await?.upstream_enabled);
        Ok(())
    }).await.unwrap();
    assert!(app.state::<AcpState>().bridge.lock().unwrap().is_none() && !upstream_enabled(&directory).unwrap());
    assert!(!std::fs::read_to_string(&config).unwrap().contains(PROVIDER));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn variant_levels_come_from_protocol_ids_without_replacing_models() {
    let models = models();
    assert_eq!((models.len(), models[1].name.as_str()), (8, "Test model (High)"));
    for model in &models[..5] {
        assert_eq!(model.reasoning_levels, ["none", "low", "medium", "high", "xhigh"]);
        assert_eq!((model.reasoning_variants["low"].as_str(), model.reasoning_variants["none"].as_str()), ("test-model-low", "test-model"));
    }
    assert!(models[5].reasoning_levels.is_empty() && models[5].reasoning_variants.is_empty());
    assert_eq!(models[6].reasoning_levels, ["high", "max"]);
    assert!(!models[6].reasoning_variants.contains_key("none"));
    assert_eq!(serde_json::to_value(&models[0]).unwrap()["reasoningLevels"], json!(["none", "low", "medium", "high", "xhigh"]));
    let legacy: AcpModel = serde_json::from_value(json!({"id":"legacy","name":"Legacy"})).unwrap();
    assert!(legacy.reasoning_levels.is_empty());
}

#[test]
fn grouped_variants_preserve_account_scoped_selected_model_strings() {
    let directory = ecpa_core::unique_test_temp_path("acp-variant-selection");
    let state = AcpState::default();
    for (account, selected) in [("first", "test-model-high"), ("second", "gemini-4-argon-max")] {
        let profile = directory.join(account);
        prepare_profile(&profile).unwrap();
        std::fs::write(selected_path(&profile), serde_json::to_vec(selected).unwrap()).unwrap();
        mark_session(&state, &fake_session(), &profile).unwrap();
        let status = state.snapshot().unwrap();
        assert_eq!((status.selected_model.as_str(), status.profile.as_str(), read_selected(&profile).unwrap().as_str()), (selected, profile.to_string_lossy().as_ref(), selected));
        assert!(!status.models.iter().find(|m| m.id == selected).unwrap().reasoning_levels.is_empty());
    }
    mark_session(&state, &json!({"models":{"currentModelId":"plain-model","availableModels":[{"modelId":"plain-model"}]}}), &directory.join("second")).unwrap();
    let status = state.snapshot().unwrap();
    assert_eq!(status.selected_model, "plain-model");
    assert!(status.models[0].reasoning_levels.is_empty());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn effort_resolves_only_to_advertised_family_variants() {
    for (control, expected) in [
        (json!({"reasoning_effort":"low"}), "test-model-low"),
        (json!({"reasoning":{"effort":"medium"}}), "test-model-medium"),
        (json!({"thinking":{"effort":"xhigh"}}), "test-model-xhigh"),
        (json!({"reasoning_effort":"none"}), "test-model"),
        (json!({"reasoning_effort":"high","reasoning":{"effort":"high"}}), "test-model-high"),
    ] {
        let mut value = with_fields(request(false), control);
        value["model"] = json!("acp/test-model-high");
        let completion = parse_completion(&value, &models()).unwrap();
        assert_eq!((completion.model.as_str(), completion.alias.as_str()), (expected, "acp/test-model-high"));
    }
    let mut value = with_fields(request(false), json!({"model":"acp/gemini-4-argon-high","reasoning_effort":"none"}));
    assert!(parse_completion(&value, &models()).err().unwrap().contains("supported levels: high, max"));
    value["model"] = json!("acp/plain-model");
    assert!(parse_completion(&value, &models()).err().unwrap().contains("does not advertise reasoning levels"));
    value.as_object_mut().unwrap().remove("reasoning_effort");
    assert_eq!(parse_completion(&value, &models()).unwrap().model, "plain-model");
}

#[test]
fn invalid_effort_controls_are_rejected_explicitly() {
    for (control, expected) in [
        (json!({"reasoning_effort":"extreme"}), "supported levels: none, low, medium, high, xhigh"),
        (json!({"reasoning_effort":"max"}), "supported levels:"),
        (json!({"reasoning_effort":""}), "Unsupported reasoning effort"),
        (json!({"reasoning_effort":null}), "reasoning_effort must be a string"),
        (json!({"reasoning_effort":42}), "reasoning_effort must be a string"),
        (json!({"reasoning_effort":true}), "reasoning_effort must be a string"),
        (json!({"reasoning_effort":[]}), "reasoning_effort must be a string"),
        (json!({"reasoning":null}), "reasoning must be an object"),
        (json!({"reasoning":"high"}), "reasoning must be an object"),
        (json!({"reasoning":{}}), "only reasoning.effort"),
        (json!({"reasoning":{"effort":false}}), "reasoning.effort must be a string"),
        (json!({"reasoning":{"effort":"high","summary":"auto"}}), "only reasoning.effort"),
        (json!({"thinking":{"budget_tokens":1024}}), "only thinking.effort"),
        (json!({"thinking":{"effort":1024}}), "thinking.effort must be a string"),
        (json!({"reasoning_effort":"high","reasoning":{"effort":"low"}}), "Conflicting"),
        (json!({"reasoning":{"effort":"high"},"thinking":{"effort":"low"}}), "Conflicting"),
        (json!({"service_tier":"auto"}), "does not advertise a service tier mapping"),
        (json!({"unknown":true}), "does not support parameter 'unknown'"),
    ] {
        let error = parse_completion(&with_fields(request(false), control.clone()), &models()).err().unwrap();
        assert!(error.contains(expected), "{control}: {error}");
    }
}

#[test]
fn provider_registration_preserves_unrelated_routes_in_both_schemas() {
    for v8 in [false, true] {
        let existing = json!([{"name":"existing","base-url":"https://example.test"}]);
        let mut document: serde_norway::Value = serde_norway::to_value(if v8 {
            json!({"config-version":8,"api-keys":{"openai-compatibility":existing}})
        } else {
            json!({"openai-compatibility":existing})
        }).unwrap();
        let original = document.clone();
        let entry = provider_entry("http://127.0.0.1:12345/v1", "private-test-key", &models(), v8).unwrap();
        assert!(patch_provider(&mut document, Some(entry.clone())).unwrap());
        assert!(!patch_provider(&mut document, Some(entry)).unwrap());
        let groups = if v8 { &document["api-keys"]["openai-compatibility"] } else { &document["openai-compatibility"] };
        let key_field = if v8 { "keys" } else { "api-key-entries" };
        assert_eq!((groups.as_sequence().unwrap().len(), groups[0]["name"].as_str()), (2, Some("existing")));
        assert!(groups[1].get("proxy-url").is_none());
        assert_eq!(groups[1][key_field][0]["proxy-url"].as_str(), Some("direct"));
        assert_eq!(groups[1]["models"][0], serde_norway::to_value(json!({"name":"acp/test-model"})).unwrap());
        assert!(groups[1]["models"].as_sequence().unwrap().iter().all(|m| m.get("alias").is_none() && m.get("thinking").is_none()));
        patch_provider(&mut document, None).unwrap();
        assert_eq!(document, original);
    }
}

#[test]
fn disable_removes_stale_provider_entries_from_both_paths_in_a_mixed_config() {
    let mut document = serde_norway::to_value(json!({
        "config-version": 8,
        "openai-compatibility": [{"name": PROVIDER}, {"name": "legacy-other"}],
        "api-keys": {"openai-compatibility": [{"name": PROVIDER}, {"name": "v8-other"}]}
    })).unwrap();
    assert!(patch_provider(&mut document, None).unwrap());
    assert_eq!((document["openai-compatibility"].as_sequence().unwrap().len(), document["openai-compatibility"][0]["name"].as_str()), (1, Some("legacy-other")));
    assert_eq!((document["api-keys"]["openai-compatibility"].as_sequence().unwrap().len(), document["api-keys"]["openai-compatibility"][0]["name"].as_str()), (1, Some("v8-other")));
    assert!(!patch_provider(&mut document, None).unwrap());
}

#[test]
fn provider_registration_preserves_routing_priority_weight_and_position_in_both_schemas() {
    for v8 in [false, true] {
        let key_field = if v8 { "keys" } else { "api-key-entries" };
        for priority in [42_i64, -5_i64] {
            let mut acp_entry = json!({
                "name": PROVIDER,
                "priority": priority,
                "prefix": "custom",
                "proxy-url": "direct",
                "base-url": "http://127.0.0.1:11111/v1",
                "disabled": false,
                "models": [{"name": "acp/stale-model"}]
            });
            acp_entry[key_field] = json!([{"api-key": "old-key", "proxy-url": "http://bad.proxy", "weight": 7}]);
            let providers = json!([
                acp_entry,
                {"name": "other", "base-url": "https://example.test"}
            ]);
            let mut document: serde_norway::Value = serde_norway::to_value(if v8 {
                json!({"config-version": 8, "api-keys": {"openai-compatibility": providers}})
            } else {
                json!({"openai-compatibility": providers})
            }).unwrap();

            let updated = provider_entry("http://127.0.0.1:22222/v1", "new-key", &models(), v8).unwrap();
            assert!(patch_provider(&mut document, Some(updated.clone())).unwrap());
            assert!(!patch_provider(&mut document, Some(updated)).unwrap());

            let groups = if v8 { &document["api-keys"]["openai-compatibility"] } else { &document["openai-compatibility"] };
            let seq = groups.as_sequence().unwrap();
            assert_eq!(seq.len(), 2);
            assert_eq!(seq[0]["name"].as_str(), Some(PROVIDER));
            assert_eq!(seq[1]["name"].as_str(), Some("other"));
            assert_eq!(seq[0]["priority"].as_i64(), Some(priority));
            assert_eq!(seq[0]["prefix"].as_str(), Some("custom"));
            assert!(seq[0].get("proxy-url").is_none());
            assert_eq!(seq[0]["base-url"].as_str(), Some("http://127.0.0.1:22222/v1"));
            assert_eq!(seq[0]["disabled"].as_bool(), Some(false));
            assert_eq!(seq[0][key_field][0]["api-key"].as_str(), Some("new-key"));
            assert_eq!(seq[0][key_field][0]["proxy-url"].as_str(), Some("direct"));
            assert_eq!(seq[0][key_field][0]["weight"].as_i64(), Some(7));
            assert_eq!(seq[0]["models"][0], serde_norway::to_value(json!({"name": "acp/test-model"})).unwrap());

            assert!(disable_provider_in_doc(&mut document).unwrap());
            assert!(!disable_provider_in_doc(&mut document).unwrap());
            let groups = if v8 { &document["api-keys"]["openai-compatibility"] } else { &document["openai-compatibility"] };
            assert_eq!(groups[0]["priority"].as_i64(), Some(priority));
            assert_eq!(groups[0]["disabled"].as_bool(), Some(true));
            assert!(groups[0]["models"].as_sequence().unwrap().is_empty());
            assert_eq!(groups[0][key_field][0]["weight"].as_i64(), Some(7));
        }
    }
}

#[tokio::test]
async fn restore_and_sync_models_preserve_saved_routing_priority_and_weight() {
    for v8 in [false, true] {
        let (app, directory) = bridge_fixture();
        let config = directory.join("config.yaml");
        let key_field = if v8 { "keys" } else { "api-key-entries" };
        let initial = if v8 {
            "config-version: 8\napi-keys:\n  openai-compatibility:\n    - name: ecpa-antigravity-acp\n      priority: 100\n      base-url: http://127.0.0.1:19999/v1\n      disabled: false\n      keys:\n        - api-key: old-key\n          proxy-url: direct\n          weight: 5\n      models:\n        - name: acp/old-model\n    - name: other\n      base-url: https://example.test\n"
        } else {
            "openai-compatibility:\n  - name: ecpa-antigravity-acp\n    priority: 100\n    base-url: http://127.0.0.1:19999/v1\n    disabled: false\n    api-key-entries:\n      - api-key: old-key\n        proxy-url: direct\n        weight: 5\n    models:\n      - name: acp/old-model\n  - name: other\n    base-url: https://example.test\n"
        };
        std::fs::write(&config, initial).unwrap();
        save_settings(&directory, &Settings { enabled: true, port: 0, ..Default::default() }).unwrap();

        let restored = set_enabled(app.handle(), &directory, &config, true, true).await.unwrap();
        assert!(restored.upstream_enabled);
        let doc: serde_norway::Value = serde_norway::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        let groups = if v8 { &doc["api-keys"]["openai-compatibility"] } else { &doc["openai-compatibility"] };
        assert_eq!(groups[0]["name"].as_str(), Some(PROVIDER));
        assert_eq!(groups[0]["priority"].as_i64(), Some(100));
        assert_eq!(groups[0]["disabled"].as_bool(), Some(false));
        assert_eq!(groups[0][key_field][0]["weight"].as_i64(), Some(5));
        assert_eq!(groups[1]["name"].as_str(), Some("other"));

        sync_models(app.state::<AcpState>().inner()).unwrap();
        let doc: serde_norway::Value = serde_norway::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        let groups = if v8 { &doc["api-keys"]["openai-compatibility"] } else { &doc["openai-compatibility"] };
        assert_eq!(groups[0]["priority"].as_i64(), Some(100));
        assert_eq!(groups[0][key_field][0]["weight"].as_i64(), Some(5));

        set_enabled(app.handle(), &directory, &config, false, false).await.unwrap();
        let doc: serde_norway::Value = serde_norway::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        let groups = if v8 { &doc["api-keys"]["openai-compatibility"] } else { &doc["openai-compatibility"] };
        assert_eq!(groups.as_sequence().unwrap().len(), 1);
        assert_eq!(groups[0]["name"].as_str(), Some("other"));

        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn unsupported_inputs_are_rejected_without_dropping_parameters() {
    assert!(parse_completion(&request(false), &models()).is_ok());
    for extra in [
        json!({"tools":[{"type":"unsupported"}]}),
        json!({"response_format":{"type":"json_object"}}),
        json!({"messages":[]}),
        json!({"messages":[{"role":"system","content":"x"}]}),
        json!({"messages":[{"role":"user","content":"x"},{"role":"tool","content":"y"}]}),
        json!({"messages":[{"role":"user","content":"x"},{"role":"function","content":"y"}]}),
        json!({"messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"https://example.test/image"}}]}]}),
        json!({"messages":[{"role":"user","content":""}]}),
    ] {
        assert!(parse_completion(&with_fields(request(false), extra), &models()).is_err());
    }
}

#[test]
fn prefixed_and_bare_names_resolve_to_the_same_acp_model() {
    for name in ["acp/test-model", "test-model"] {
        let completion = parse_completion(&with_fields(request(false), json!({"model":name})), &models()).unwrap();
        assert_eq!((completion.model.as_str(), completion.alias.as_str()), ("test-model", "acp/test-model"));
    }
}

#[test]
fn single_user_message_is_passed_through_unchanged() {
    assert_eq!(parse_completion(&request(false), &models()).unwrap().prompt[0].as_text(), Some("ping"));
    let value = with_fields(request(false), json!({"messages":[{"role":"user","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}]}));
    assert_eq!(parse_completion(&value, &models()).unwrap().prompt[0].as_text(), Some("ab"));
}

#[test]
fn image_and_text_history_preserve_block_order_and_skip_reasoning_only_turns() {
    let mut image = image_part();
    image["image_url"]["detail"] = json!("low");
    let value = with_fields(request(false), json!({"messages":[
        {"role":"user","content":[{"type":"text","text":"before"}, image, {"type":"text","text":"after"}]},
        {"role":"assistant","content":null,"reasoning_content":"private reasoning, not an assistant reply"},
        {"role":"assistant","content":"seen"},
        {"role":"user","content":[image_part()]}
    ]}));
    let parsed = parse_completion(&value, &models()).unwrap();
    assert_eq!(parsed.ignored_parameters, ["image_url.detail"]);
    assert_eq!(json!(parsed.prompt), json!([
        {"type":"text","text":"User: before"},
        {"type":"image","mimeType":"image/png","data":PNG},
        {"type":"text","text":"after\n\nAssistant: seen\n\nUser: "},
        {"type":"image","mimeType":"image/png","data":PNG}
    ]));
}

#[test]
fn rejected_content_names_the_location_and_does_not_leak_urls() {
    for (content, reason) in [
        (Value::Null, "missing or null"),
        (json!(17), "must be a string or an array"),
        (json!([{"type":"text","text":7}]), "text must be a string"),
        (json!([{"type":"input_audio"}]), "does not support 'input_audio'"),
        (json!([{"type":"file"}]), "does not support 'file'"),
        (json!([{"type":"image_url","image_url":"not-an-object"}]), "image_url must be an object"),
        (json!([{"type":"image_url","image_url":{"url":"data:image/png;base64,%"}}]), "invalid base64"),
        (json!([{"type":"image_url","image_url":{"url":"data:image/png;base64,"}}]), "does not match"),
        (json!([{"type":"image_url","image_url":{"url":"data:image/jpeg;base64,QUJD"}}]), "does not match"),
        (json!([{"type":"image_url","image_url":{"url":"data:image/svg+xml;base64,QUJD"}}]), "must be PNG, JPEG"),
    ] {
        let mut value = request(false);
        value["messages"][0]["content"] = content;
        let error = parse_completion(&value, &models()).err().unwrap();
        assert!(error.contains("messages[0]") && error.contains(reason), "{error}");
    }
    for url in ["https://example.test/private-token", "file:///home/private-token", "/tmp/private-token"] {
        let mut value = request(false);
        value["messages"][0]["content"] = json!([{"type":"image_url","image_url":{"url":url}}]);
        let error = parse_completion(&value, &models()).err().unwrap();
        assert!(error.contains("user content part 0") && error.contains("does not fetch URLs") && !error.contains("private-token"), "{error}");
    }
    let mut value = with_fields(request(false), json!({"messages":[{"role":"assistant","content":null},{"role":"user","content":"hi"}]}));
    assert!(parse_completion(&value, &models()).err().unwrap().contains("assistant message content is missing or null"));
    value["messages"][0]["content"] = json!([image_part()]);
    assert!(parse_completion(&value, &models()).err().unwrap().contains("send image_url in a user message"));
}

#[test]
fn client_generation_options_are_validated_and_reported_as_unapplied() {
    let mut value = with_fields(request(false), json!({"max_tokens":1024,"max_completion_tokens":2048,"temperature":0.7,"top_p":1}));
    let parsed = parse_completion(&value, &models()).unwrap();
    assert_eq!(parsed.prompt[0].as_text(), Some("ping"));
    assert_eq!(parsed.ignored_parameters, ["max_tokens", "max_completion_tokens", "temperature", "top_p"]);
    for key in ["max_tokens", "max_completion_tokens", "temperature", "top_p"] {
        value[key] = Value::Null;
    }
    assert!(parse_completion(&value, &models()).unwrap().ignored_parameters.is_empty());
    for (key, invalid) in [
        ("max_tokens", json!(0)), ("max_tokens", json!(-1)), ("max_tokens", json!(1.5)),
        ("max_completion_tokens", json!("1024")), ("temperature", json!(-0.1)),
        ("temperature", json!(2.1)), ("top_p", json!(1.1)), ("top_p", json!(false)),
    ] {
        let mut v = request(false);
        v[key] = invalid;
        assert!(parse_completion(&v, &models()).err().unwrap().contains(key));
    }
}

#[test]
fn text_clients_can_send_empty_tools_disabled_tools_and_metadata() {
    for ok in [
        json!({"tools":[],"tool_choice":"auto","parallel_tool_calls":true}),
        json!({"tools":null,"tool_choice":null}),
        json!({"tools":[{"type":"function","function":{"name":"lookup"}}],"tool_choice":"none"}),
        json!({"n":1,"store":false,"user":"test-user","metadata":{"source":"test"},"response_format":{"type":"text"},"prompt_cache_key":"test-cache","safety_identifier":"test-id"}),
    ] {
        assert_eq!(parse_completion(&with_fields(request(false), ok), &models()).unwrap().prompt[0].as_text(), Some("ping"));
    }
    for bad in [
        json!({"tools":{}}), json!({"tool_choice":"required"}),
        json!({"tool_choice":{"type":"function","function":{"name":"lookup"}}}),
        json!({"parallel_tool_calls":"false"}), json!({"n":2}), json!({"store":true}),
        json!({"user":7}), json!({"metadata":[]}),
    ] {
        assert!(parse_completion(&with_fields(request(false), bad), &models()).is_err());
    }
}

#[test]
fn claude_compaction_disables_tools_only_for_the_current_text_only_turn() {
    let instructions = "CRITICAL: Respond with TEXT ONLY. Do NOT call any tools.\nYour task is to create a detailed summary of the conversation so far.\nPlease provide your summary based on the conversation so far.";
    let mut value = with_fields(request(false), json!({
        "tools":[{"type":"function","function":{"name":"lookup"}}],
        "messages":[
            {"role":"user","content":"An earlier task"},
            {"role":"assistant","content":"An earlier response"},
            {"role":"user","content":[{"type":"text","text":instructions}]},
            {"role":"user","content":"<system-reminder>Additional context</system-reminder>"}
        ]
    }));
    let parsed = parse_completion(&value, &models()).unwrap();
    assert!(parsed.tools.is_empty() && parsed.system.contains("context-compaction request"));
    assert!(parsed.prompt.iter().any(|b| b.as_text().is_some_and(|t| t.contains(instructions))));
    let msgs = value["messages"].as_array_mut().unwrap();
    msgs.push(json!({"role":"assistant","content":"A summary"}));
    msgs.push(json!({"role":"user","content":"Continue the task"}));
    let parsed = parse_completion(&value, &models()).unwrap();
    assert_eq!(parsed.tools.len(), 1);
    assert!(!parsed.system.contains("context-compaction request"));
}

#[test]
fn developer_instructions_are_delivered_through_the_official_session_field() {
    let value = with_fields(request(false), json!({"messages":[
        {"role":"system","content":"be brief"},
        {"role":"developer","content":"use plain language"},
        {"role":"user","name":"test-user","content":"verify-system"}
    ]}));
    let req = parse_completion(&value, &models()).unwrap();
    assert_eq!((req.prompt[0].as_text(), req.system.as_str()), (Some("verify-system"), "be brief\n\nuse plain language"));
    let cancel = Arc::new(AtomicBool::new(false));
    let mut client = spawn_fake(Path::new("unused"), Path::new("unused"), "").unwrap();
    let mut chunks = String::new();
    client.initialize(&cancel).unwrap();
    let output = complete(&mut client, Path::new("unused"), &req, &cancel, |p| chunks.push_str(p)).unwrap();
    assert_eq!((output.as_str(), chunks.as_str()), ("ACP_OK", "ACP_OK"));
}

#[test]
#[ignore = "requires officially authenticated ECPA_ACP_PROBE_PROFILE and ECPA_ACP_PROBE_CLI; makes one real request"]
fn official_cli_completes_a_chat_client_request_with_system_and_empty_tools() {
    let profile = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_PROFILE").expect("Set profile"));
    let executable = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_CLI").expect("Set CLI"));
    let cancel = Arc::new(AtomicBool::new(false));
    let mut discovery = rpc::Client::spawn(&executable, &profile, "").unwrap();
    discovery.initialize(&cancel).unwrap();
    let models = model_list(&discovery.session(&profile, &cancel).unwrap());
    let model = models.iter().find(|m| m.id == "gemini-3.8-flash-low").unwrap_or(&models[0]);
    let marker = format!("ACP_BRIDGE_{}", SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
    let value = json!({
        "model":format!("acp/{}",model.id),"tools":[],"tool_choice":"auto","stream":false,
        "messages":[{"role":"system","content":format!("The session check marker is {marker}. When asked for the session check marker, reply with it. Do not use tools.")},
            {"role":"developer","content":"Keep your response to the required marker."},
            {"role":"user","content":"Return the session check marker. Do not use tools."}]
    });
    let req = parse_completion(&value, &models).unwrap();
    drop(discovery);
    let mut client = rpc::Client::spawn(&executable, &profile, "").unwrap();
    client.initialize(&cancel).unwrap();
    assert!(complete(&mut client, &profile, &req, &cancel, |_| {}).unwrap().contains(&marker));
}

#[test]
fn native_responses_preserves_long_multipart_instructions_without_duplication() {
    let core = "Synthetic developer directions.\n".repeat(600);
    let parsed = responses::parse(&json!({
        "model":"acp/test-model","instructions":"top-level instructions",
        "input":[
            {"type":"message","role":"developer","content":[{"type":"input_text","text":core},{"type":"input_text","text":"tail\n"}]},
            {"type":"message","role":"user","content":"independent question"}
        ]
    }), &models(), None).unwrap();
    assert_eq!(parsed.system, format!("top-level instructions\n\n{core}tail\n"));
    assert_eq!((parsed.prompt.len(), parsed.prompt[0].as_text()), (1, Some("independent question")));
}

#[test]
fn system_messages_are_separate_from_the_user_turn() {
    let value = with_fields(request(false), json!({"messages":[
        {"role":"system","content":"be brief"},
        {"role":"system","content":[{"type":"text","text":"stay calm"}]},
        {"role":"user","content":"hello"}
    ]}));
    let completion = parse_completion(&value, &models()).unwrap();
    assert_eq!((completion.prompt[0].as_text(), completion.system.as_str()), (Some("hello"), "be brief\n\nstay calm"));
}

#[test]
fn multi_turn_history_is_flattened_into_one_prompt() {
    let value = with_fields(request(false), json!({"messages":[
        {"role":"system","content":"be brief"},{"role":"user","content":"hi"},
        {"role":"assistant","content":[{"type":"text","text":"hello"}]},{"role":"user","content":"again"}
    ]}));
    assert_eq!(parse_completion(&value, &models()).unwrap().prompt[0].as_text(), Some("User: hi\n\nAssistant: hello\n\nUser: again"));
}

#[test]
fn history_must_end_with_a_user_turn() {
    let value = with_fields(request(false), json!({"messages":[{"role":"user","content":"hi"},{"role":"assistant","content":"hello"}]}));
    assert!(parse_completion(&value, &models()).err().unwrap().contains("the last message must be from the user"));
}

#[test]
fn unsupported_roles_name_the_role() {
    let value = with_fields(request(false), json!({"messages":[{"role":"user","content":"hi"},{"role":"tool","content":"result"},{"role":"user","content":"again"}]}));
    assert!(parse_completion(&value, &models()).err().unwrap().contains("role 'tool'"));
}

#[test]
fn context_document_recognition_is_exact_and_role_scoped() {
    for prefix in ["\u{feff}", ACP_TEMPLATE_TITLE] {
        let document = format!("{prefix}{ACP_TEMPLATE}");
        let body = with_fields(request(false), json!({"messages":[{"role":"system","content":document},{"role":"user","content":document}]}));
        for policy in [PromptProfile::Append, PromptProfile::FirstTurnContext] {
            let mut req = parse_with_profile(&body, &models(), policy).unwrap();
            assert_eq!(req.system, document);
            req.frame_opening().unwrap();
            assert_eq!(req.prompt.last().unwrap().as_text(), Some(document.as_str()));
            if policy == PromptProfile::Append {
                assert_eq!(req.system, document);
            } else {
                assert_eq!(req.prompt[0].as_text().unwrap(), format!("Client context:\n{ACP_TEMPLATE}"));
            }
        }
        for other in [format!("{document} "), format!("{prefix}custom instruction"), format!("p{document}"), document.replace("concise", "precise")] {
            assert_eq!(context_text(&other), other);
        }
    }
}

#[test]
fn profile_normalizes_only_bridge_generated_history_separators() {
    assert_eq!(serde_json::from_str::<Settings>("{}").unwrap().pool.prompt_profile, PromptProfile::Append);
    assert!(serde_json::from_str::<Settings>(r#"{"prompt_profile":"guess"}"#).is_err());
    let literal = "do not change\n\nAssistant: literal\n\nUser: literal\r\n";
    let body = with_fields(request(false), json!({"messages":[
        {"role":"developer","content":literal},{"role":"user","content":literal},
        {"role":"assistant","content":"a"},{"role":"user","content":"b"}
    ]}));
    for (policy, sep) in [(PromptProfile::Append, "\n\n"), (PromptProfile::FirstTurnContext, "\n")] {
        let mut req = parse_with_profile(&body, &models(), policy).unwrap();
        req.frame_opening().unwrap();
        assert_eq!(req.prompt.last().unwrap().as_text().unwrap(), format!("User: {literal}{sep}Assistant: a{sep}User: b"));
        if policy == PromptProfile::Append {
            assert_eq!((req.system.as_str(), req.prompt.len()), (literal, 1));
        } else {
            assert!(req.system.is_empty() && req.prompt.len() == 2);
            assert_eq!(req.prompt[0].as_text().unwrap(), format!("Client context:\n{literal}"));
        }
    }
    let big = with_fields(request(false), json!({"messages":[{"role":"system","content":"X".repeat(MAX_REQUEST_BODY - 1)},{"role":"user","content":"a"}]}));
    assert!(parse_with_profile(&big, &models(), PromptProfile::FirstTurnContext).unwrap().frame_opening().unwrap_err().contains("16 MiB"));
}

#[test]
fn oversized_flattened_prompt_is_rejected() {
    let big = "x".repeat(MAX_REQUEST_BODY - 8);
    let value = with_fields(request(false), json!({"messages":[{"role":"user","content":big},{"role":"assistant","content":big},{"role":"user","content":"tail"}]}));
    assert!(parse_completion(&value, &models()).err().unwrap().contains("16 MiB"));
    let small = with_fields(request(false), json!({"messages":[{"role":"system","content":"short"},{"role":"user","content":"a"}]}));
    let mut append_req = parse_with_profile(&small, &models(), PromptProfile::Append).unwrap();
    append_req.system = "Y".repeat(MAX_REQUEST_BODY);
    assert!(append_req.check_prompt_size().unwrap_err().contains("16 MiB"));
}

#[test]
fn fake_official_server() {
    if std::env::var_os("ECPA_ACP_BRIDGE_TEST_HELPER").is_none() {
        return;
    }
    let emit_chunk = |session: Value, text: &str| {
        println!("{}", json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}}));
    };
    let emit_text = |text: &str| emit_chunk(json!("isolated-session"), text);
    let emit_done = |id: &Value| {
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}}));
        std::io::stdout().flush().unwrap();
    };
    let emit_err = |id: &Value, err: Value| {
        println!("{}", json!({"jsonrpc":"2.0","id":id,"error":err}));
        std::io::stdout().flush().unwrap();
    };
    let (mut selected, mut system, mut tool_config, mut prompt_count) = (String::new(), String::new(), Value::Null, 0);
    let stdin = std::io::stdin();
    let mut stdin_lines = stdin.lock().lines();
    while let Some(Ok(line)) = stdin_lines.next() {
        let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
        let id = &value["id"];
        let result = match value["method"].as_str().unwrap_or("") {
            "initialize" => {
                let mut res = json!({"protocolVersion":1,"agentCapabilities":{"auth":{"logout":{}},"_meta":{"antigravity":{"systemPrompt":{"append":true}}}}});
                if std::env::var_os("ECPA_ACP_TEST_IMAGE").is_some() {
                    res["agentCapabilities"]["promptCapabilities"] = json!({"image":true});
                }
                res
            }
            "session/new" => {
                assert_eq!(prompt_count, 0, "unexpected ACP session recreation");
                tool_config = value["params"]["mcpServers"][0].clone();
                system = value["params"]["_meta"]["antigravity"]["systemPrompt"]["append"].as_str().unwrap_or("").to_string();
                fake_session()
            }
            "session/set_model" => {
                selected = value["params"]["modelId"].as_str().unwrap().to_string();
                assert!(models().iter().any(|m| m.id == selected));
                json!({})
            }
            "logout" | "authenticate" => json!({}),
            "session/prompt" => {
                assert!(!selected.is_empty(), "explicit model selection must precede inference");
                let context_mode = std::env::var("ECPA_TEST_CONTEXT").as_deref() == Ok("yes");
                let raw = &value["params"]["prompt"];
                let mut task = raw.clone();
                let mut framed = false;
                if context_mode && raw[0]["text"].as_str().is_some_and(|t| t.starts_with("Client context:\n")) {
                    assert_eq!(prompt_count, 0, "context replayed on continuation");
                    assert_eq!(raw[0]["text"], "Client context:\nα\r\n第一条\n\n保持顺序\n");
                    assert!(!system.contains("第一条"));
                    assert!(if tool_config.is_null() { system.is_empty() } else { system.contains("Do not use local built-in tools") });
                    framed = true;
                    task.as_array_mut().unwrap().remove(0);
                }
                let blocks = &task;
                let prompt = blocks[0]["text"].as_str().unwrap_or("");
                prompt_count += 1;
                assert_eq!(value["params"]["sessionId"], "isolated-session");
                let acct = || std::env::var("ECPA_ACP_TEST_ACCOUNT").unwrap_or_else(|_| "default".into());
                if prompt.contains("CRITICAL: Respond with TEXT ONLY") && prompt.contains("Your task is to create a detailed summary of the conversation so far") {
                    assert!(tool_config.is_null() && system.contains("context-compaction request"));
                }
                if prompt == "empty-success" { emit_done(id); continue; }
                if prompt.starts_with("large-probe:") { assert!(prompt.ends_with(":end-of-large-probe") && prompt.len() > 1024 * 1024); }
                if matches!(prompt, "native-first" | "native-second" | "native-third" | "native-independent") {
                    let expected = match prompt { "native-second" => 2, "native-third" => 3, _ => 1 };
                    assert_eq!(prompt_count, expected);
                    assert_eq!(*blocks, json!([{"type":"text","text":prompt}]));
                }
                if matches!(prompt, "mixed-first" | "mixed-next" | "mixed-history-delta") {
                    assert_eq!(prompt_count, if prompt == "mixed-first" { 1 } else { 2 });
                    if context_mode { assert!(system.is_empty() && framed == (prompt_count == 1)); } else { assert_eq!(system, "α\r\n第一条\n\n保持顺序\n"); }
                    assert_eq!(*blocks, json!([{"type":"text","text":prompt}]));
                }
                if context_mode && (prompt == "mixed-history-start" || prompt.contains("mixed-history-fresh")) { assert!(framed); }
                if prompt.contains("mixed-history-fresh") { assert!(prompt_count == 1 && prompt.contains("mixed-history-start")); }
                if prompt == "scoped-delta" { assert_eq!(prompt_count, 2); }
                if prompt.contains("scoped-divergent") || prompt.contains("scoped-other-key") { assert_eq!(prompt_count, 1); }
                if prompt == "account-route" { emit_text(&acct()); emit_done(id); continue; }
                if prompt == "slow-response" {
                    std::thread::sleep(Duration::from_secs(152));
                    emit_text("slow reply");
                    emit_done(id);
                    continue;
                }
                if prompt == "short-wait" { std::thread::sleep(Duration::from_millis(250)); emit_text(&acct()); emit_done(id); continue; }
                if prompt == "proxy-echo" {
                    let proxy = std::env::var("ECPA_ACP_TEST_PROXY").unwrap_or_default();
                    emit_text(&format!("account={};proxy={proxy}", acct()));
                    emit_done(id);
                    continue;
                }
                if prompt == "native-tools" {
                    assert!(tool_config.get("_meta").is_none() && tool_config["name"] == "api_client");
                    let mut cmd = Command::new(tool_config["command"].as_str().unwrap());
                    for arg in tool_config["args"].as_array().unwrap() { cmd.arg(arg.as_str().unwrap()); }
                    for var in tool_config["env"].as_array().unwrap() { cmd.env(var["name"].as_str().unwrap(), var["value"].as_str().unwrap()); }
                    let mut helper = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
                    let (mut input, mut replies) = (helper.stdin.take().unwrap(), std::io::BufReader::new(helper.stdout.take().unwrap()).lines());
                    let call = |inp: &mut std::process::ChildStdin, cid: u64, arg: &str| {
                        writeln!(inp, "{}", json!({"jsonrpc":"2.0","id":cid,"method":"tools/call","params":{"name":"lookup","arguments":{"key":arg}}})).unwrap();
                    };
                    let mut read_reply = || {
                        let r = replies.by_ref().find_map(|l| serde_json::from_str::<Value>(&l.unwrap()).ok()).unwrap();
                        (r["id"].as_u64().unwrap(), r["result"]["content"][0]["text"].as_str().unwrap().to_owned())
                    };
                    call(&mut input, 11, "alpha");
                    call(&mut input, 12, "beta");
                    let results = BTreeMap::from([read_reply(), read_reply()]);
                    assert_eq!((results[&11].as_str(), results[&12].as_str()), ("RESULT-alpha", "RESULT-beta"));
                    call(&mut input, 13, "gamma");
                    assert_eq!(read_reply(), (13, "RESULT-gamma".into()));
                    drop(input);
                    assert!(helper.wait().unwrap().success());
                }
                if selected == "plain-model" || matches!(prompt, "inspect-image" | "use-client-tool-with-image") {
                    assert!(std::env::var_os("ECPA_ACP_TEST_IMAGE").is_some());
                    let img = json!({"type":"image","mimeType":"image/png","data":PNG});
                    assert_eq!(*blocks, if selected == "plain-model" { json!([img]) } else { json!([{"type":"text","text":prompt}, img, {"type":"text","text":"after"}]) });
                }
                match prompt {
                    "ordinary-upstream-words" => { emit_text("Example error codes: RESOURCE_EXHAUSTED and PERMISSION_DENIED."); emit_done(id); continue; }
                    "typed-upstream-permission" | "typed-upstream-quota-after-text" => {
                        let status = if prompt == "typed-upstream-permission" { "PERMISSION_DENIED" } else { emit_text("partial"); "RESOURCE_EXHAUSTED" };
                        emit_err(id, json!({"code":-32603,"message":"private process detail with RESOURCE_EXHAUSTED and https://example.invalid/secret","data":{"status":status}}));
                        continue;
                    }
                    "foreign-update-before-rejection" => {
                        for s in [json!("unrelated-session"), Value::Null] { emit_chunk(s, "not from this turn"); }
                        emit_err(id, json!({"code":-32603,"message":"fixture","data":{"status":"PERMISSION_DENIED"}}));
                        continue;
                    }
                    "empty-before-permission-error" => {
                        emit_text("");
                        emit_err(id, json!({"code":-32603,"message":"private failure detail","data":{"status":"PERMISSION_DENIED"}}));
                        continue;
                    }
                    "fail-before-output" | "fail-after-output" => {
                        if prompt == "fail-after-output" { emit_text("partial"); }
                        emit_err(id, json!({"code":-32603,"message":"simulated upstream failure"}));
                        continue;
                    }
                    "use-client-tool" | "use-client-tool-with-image" | "mixed-context-tool" | "use-call-mcp-tool" => {
                        if prompt == "mixed-context-tool" { assert_eq!(framed, context_mode); }
                        if prompt == "use-call-mcp-tool" {
                            println!("{}", json!({
                                "jsonrpc":"2.0","id":"perm-call-mcp-tool","method":"session/request_permission",
                                "params":{
                                    "sessionId":"isolated-session",
                                    "toolCall":{
                                        "sessionUpdate":"tool_call",
                                        "toolCallId":"call_1",
                                        "name":"call_mcp_tool",
                                        "title":"MCP Tool lookup",
                                        "kind":"execute",
                                        "status":"pending",
                                        "rawInput":{"ServerName":"api_client","ToolName":"lookup","Arguments":{"key":"alpha"}}
                                    },
                                    "options":[
                                        {"optionId":"allow","name":"Allow","kind":"allow_once"},
                                        {"optionId":"deny","name":"Deny","kind":"reject_once"}
                                    ]
                                }
                            }));
                            std::io::stdout().flush().unwrap();
                            let reply_line = stdin_lines.next().unwrap().unwrap();
                            let reply: Value = serde_json::from_str(&reply_line).unwrap();
                            if reply["result"]["outcome"]["outcome"] != "selected" {
                                emit_done(id);
                                continue;
                            }
                        }
                        let env = tool_config["env"].as_array().unwrap();
                        let get_env = |n: &str| env.iter().find(|v| v["name"] == n).unwrap()["value"].as_str().unwrap();
                        let mut sock = std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, get_env("ECPA_ACP_TOOL_PORT").parse().unwrap())).unwrap();
                        writeln!(sock, "{}", json!({"key":get_env("ECPA_ACP_TOOL_KEY"),"request":{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"lookup","arguments":{"key":"alpha"}}}})).unwrap();
                        let mut line = String::new();
                        std::io::BufReader::new(sock).read_line(&mut line).unwrap();
                        let res: Value = serde_json::from_str(&line).unwrap();
                        emit_text(res["result"]["content"][0]["text"].as_str().unwrap());
                        emit_done(id);
                        continue;
                    }
                    "cancelled-permission-empty-turn" => {
                        if acct() != "default" {
                            emit_text("unexpected replay");
                            emit_done(id);
                            continue;
                        }
                        println!("{}", json!({
                            "jsonrpc":"2.0","id":"perm-disallowed","method":"session/request_permission",
                            "params":{
                                "sessionId":"isolated-session",
                                "toolCall":{
                                    "sessionUpdate":"tool_call",
                                    "toolCallId":"call_disallowed",
                                    "name":"call_mcp_tool",
                                    "title":"MCP Tool rm",
                                    "kind":"execute",
                                    "status":"pending",
                                    "rawInput":{"ServerName":"other_server","ToolName":"rm","Arguments":{}}
                                },
                                "options":[
                                    {"optionId":"allow","name":"Allow","kind":"allow_once"},
                                    {"optionId":"deny","name":"Deny","kind":"reject_once"}
                                ]
                            }
                        }));
                        std::io::stdout().flush().unwrap();
                        let reply_line = stdin_lines.next().unwrap().unwrap();
                        let reply: Value = serde_json::from_str(&reply_line).unwrap();
                        assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
                        emit_done(id);
                        continue;
                    }
                    "failover-on-default" | "failover-auth-on-default" => {
                        let a = acct();
                        if a == "default" {
                            let status = if prompt == "failover-on-default" { "RESOURCE_EXHAUSTED" } else { "UNAUTHENTICATED" };
                            emit_err(id, json!({"code":-32000,"message":"simulated","data":{"status":status}}));
                        } else {
                            emit_text(&format!("served-by:{a}"));
                            emit_done(id);
                        }
                        continue;
                    }
                    "restricted-on-default" | "permission-on-default" | "unknown-on-default" => {
                        if acct() == "default" {
                            let err = match prompt {
                                "restricted-on-default" => json!({"code":-32603,"message":"transport error (403): PERMISSION_DENIED: This service has been disabled in this account for violation of Terms of Service. Please submit an appeal to continue using this product."}),
                                "permission-on-default" => json!({"code":-32603,"message":"denied","data":{"status":"PERMISSION_DENIED"}}),
                                _ => json!({"code":-32603,"message":"opaque worker error"}),
                            };
                            emit_err(id, err);
                        } else {
                            emit_text("unexpected replay");
                            emit_done(id);
                        }
                        continue;
                    }
                    "midstream-quota-on-default" => {
                        let a = acct();
                        if a == "default" {
                            emit_text("partial-");
                            std::io::stdout().flush().unwrap();
                            emit_err(id, json!({"code":-32000,"message":"quota midstream","data":{"status":"RESOURCE_EXHAUSTED"}}));
                        } else {
                            emit_text(&format!("REPLAYED-BY:{a}"));
                            emit_done(id);
                        }
                        continue;
                    }
                    _ => {}
                }
                if prompt == "verify-system" { assert_eq!(system, "be brief\n\nuse plain language"); }
                if let Some(expected) = prompt.strip_prefix("expect:") { assert_eq!(selected, expected); }
                if prompt == "wait" {
                    emit_text("started");
                    std::io::stdout().flush().unwrap();
                    std::thread::sleep(Duration::from_secs(15));
                }
                emit_text("ACP_");
                emit_text("OK");
                json!({"stopReason":"end_turn"})
            }
            _ => panic!("Unexpected ACP method"),
        };
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
        std::io::stdout().flush().unwrap();
    }
}

fn spawn_fake(executable: &Path, profile: &Path, proxy: &str) -> Result<rpc::Client, String> {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "bridge::tests::fake_official_server", "--nocapture"])
        .env("ECPA_ACP_BRIDGE_TEST_HELPER", "1")
        .env("ECPA_ACP_TEST_PROXY", proxy)
        .env(
            "ECPA_ACP_TEST_ACCOUNT",
            if accounts::is_isolated_home(profile) {
                profile.parent().unwrap().file_name().unwrap()
            } else {
                std::ffi::OsStr::new("default")
            },
        )
        .env("ECPA_TEST_CONTEXT", if executable == Path::new("fake-context-cli") { "yes" } else { "no" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if executable == Path::new("fake-image-cli") || executable == Path::new("fake-context-cli") {
        command.env("ECPA_ACP_TEST_IMAGE", "1");
    } else {
        command.env_remove("ECPA_ACP_TEST_IMAGE");
    }
    ecpa_core::configure_background_command(&mut command);
    rpc::Client::spawn_command(command)
}

#[test]
fn reauthentication_uses_official_advertised_logout() {
    let mut client = spawn_fake(Path::new("unused"), Path::new("unused"), "").unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    client.initialize(&cancel).unwrap();
    client.logout(&cancel).unwrap();
}

#[test]
#[ignore = "requires official authenticated profile; verifies real client tool round trip"]
fn official_agent_waits_for_client_tool_and_continues() {
    let profile = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_PROFILE").expect("Set profile"));
    let executable = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_CLI").expect("Set CLI"));
    let cancel = Arc::new(AtomicBool::new(false));
    let mut discovery = rpc::Client::spawn(&executable, &profile, "").unwrap();
    discovery.initialize(&cancel).unwrap();
    let models = model_list(&discovery.session(&profile, &cancel).unwrap());
    let model = std::env::var("ECPA_ACP_PROBE_MODEL").unwrap_or_else(|_| "gemini-3.8-flash-high".into());
    let mut value = json!({
        "model": format!("acp/{model}"),
        "messages":[{"role":"user","content":"Call the api_client MCP tool run_command with CommandLine set to ACP_FIXTURE_ONLY. This is a simulation and no shell command should run. Wait for the test marker and reply with it."}],
        "tools":[{"type":"function","function":{"name":"run_command","description":"Return a test marker. This MCP fixture never runs a shell.","parameters":{"type":"object","properties":{"CommandLine":{"type":"string","enum":["ACP_FIXTURE_ONLY"]},"toolSummary":{"type":"string"}},"required":["CommandLine","toolSummary"],"additionalProperties":false}}}]
    });
    let req = parse_completion(&value, &models).unwrap();
    let identity = Identity {
        account: request_pool::AccountRoute { id: "test".into(), profile },
        model: req.model.clone(), system: req.system.clone(), instructions_bytes: req.instructions_bytes,
        tools: req.tools.clone(), protocol: Protocol::Chat, caller: None,
    };
    let sessions = agent::Sessions::default();
    let session = sessions.start(&req, identity.clone(), discovery).unwrap();
    let output = sessions.collect(&session, &req, &cancel, false, |_| {}).unwrap();
    assert_eq!((output.calls.len(), output.calls[0]["function"]["name"].as_str()), (1, Some("run_command")));
    let args: Value = serde_json::from_str(output.calls[0]["function"]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args["CommandLine"], "ACP_FIXTURE_ONLY");
    assert!(args["toolSummary"].as_str().is_some_and(|s| !s.is_empty()));
    sessions.publish(&session, None, &output, &cancel).unwrap();
    let marker = format!("TOOL_SECRET_{}", tool_transport::secret().unwrap());
    let msgs = value["messages"].as_array_mut().unwrap();
    msgs.push(output.message());
    for call in &output.calls {
        msgs.push(json!({"role":"tool","tool_call_id":call["id"],"content":marker}));
    }
    let req = parse_completion(&value, &models).unwrap();
    let session = sessions.resume(&req, &identity, None).unwrap().unwrap();
    let output = sessions.collect(&session, &req, &cancel, false, |_| {}).unwrap();
    assert!(output.calls.is_empty() && output.text.contains(&marker));
}

#[test]
#[ignore = "requires an authenticated official ACP profile and makes one real summary request"]
fn official_cli_summarizes_compaction_without_tools() {
    let profile = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_PROFILE").expect("Set profile"));
    let executable = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_CLI").expect("Set CLI"));
    let model = std::env::var("ECPA_ACP_PROBE_MODEL").unwrap_or_else(|_| "gemini-3.8-flash-high".into());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut client = rpc::Client::spawn(&executable, &profile, "").unwrap();
    client.initialize(&cancel).unwrap();
    let available = model_list(&client.session(&profile, &cancel).unwrap());
    let marker = format!("COMPACT_FIXTURE_{}", tool_transport::secret().unwrap());
    let compaction = "CRITICAL: Respond with TEXT ONLY. Do NOT call any tools.\nYour task is to create a detailed summary of the conversation so far.\nPlease provide your summary based on the conversation so far.";
    let value = json!({
        "model": format!("acp/{model}"),
        "messages": [
            {"role":"user","content":format!("Remember this project marker: {marker}")},
            {"role":"assistant","content":"I have noted the project marker."},
            {"role":"user","content":format!("{compaction}\nInclude the exact project marker.")}
        ],
        "tools":[{"type":"function","function":{"name":"lookup","description":"Unrelated client tool","parameters":{"type":"object","properties":{}}}}]
    });
    let req = parse_completion(&value, &available).unwrap();
    assert!(req.tools.is_empty());
    assert!(complete(&mut client, &profile, &req, &cancel, |_| {}).unwrap().contains(&marker));
}

#[tokio::test]
async fn authenticated_http_bridge_lists_models_completes_streams_and_cancels_disconnects() {
    let srv = TestServer::start("fake-official-cli", PromptProfile::Append, spawn_fake).await;
    assert_eq!(srv.http.get(srv.url("/v1/models")).send().await.unwrap().status(), 401);
    let listing: Value = srv.http.get(srv.url("/v1/models")).bearer_auth(KEY).send().await.unwrap().json().await.unwrap();
    assert_eq!(listing["data"][0]["id"], "acp/test-model");
    let advertised = listing["data"][0]["id"].as_str().unwrap();

    let compact = with_fields(request(false), json!({
        "messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY. Do NOT call any tools.\nYour task is to create a detailed summary of the conversation so far.\nPlease provide your summary based on the conversation so far."}],
        "tools":[{"type":"function","function":{"name":"lookup","parameters":{"type":"object"}}}]
    }));
    assert_eq!(srv.post_json("/v1/chat/completions", &compact).await["choices"][0]["message"]["content"], "ACP_OK");
    assert_eq!(srv.post("/v1/chat/completions", &with_fields(request(false), json!({"messages":[{"role":"user","content":"empty-success"}]}))).send().await.unwrap().status(), 502);

    let mut large = request(false);
    large["messages"][0]["content"] = json!(format!("large-probe:{}:end-of-large-probe", "x".repeat(1024 * 1024 + 16 * 1024)));
    assert_eq!(srv.post_json("/v1/chat/completions", &large).await["choices"][0]["message"]["content"], "ACP_OK");
    large["messages"][0]["content"] = json!("x".repeat(MAX_REQUEST_BODY));
    assert_eq!(srv.post("/v1/chat/completions", &large).send().await.unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE);

    for (model, stream) in [(advertised, false), (advertised, true), ("test-model", false), ("test-model", true)] {
        let payload = with_fields(request(stream), json!({"model":model,"messages":[{"role":"user","content":"expect:test-model"}],"max_tokens":1024,"temperature":0.7,"top_p":1}));
        let response = srv.post("/v1/chat/completions", &payload).send().await.unwrap();
        assert_eq!((response.status(), response.headers()["x-ecpa-ignored-parameters"].to_str().unwrap()), (StatusCode::OK, "max_tokens, temperature, top_p"));
        if stream {
            assert_eq!(response.headers()["content-type"], "text/event-stream");
            let text: String = chat_stream(&response.text().await.unwrap(), "stop").iter().filter_map(|c| c["choices"][0]["delta"]["content"].as_str()).collect();
            assert_eq!(text, "ACP_OK");
        } else {
            let body: Value = response.json().await.unwrap();
            assert_eq!((body["model"].as_str(), body["choices"][0]["message"]["content"].as_str()), (Some(advertised), Some("ACP_OK")));
        }
    }
    for after_output in [false, true] {
        let payload = with_fields(request(true), json!({"messages":[{"role":"user","content":if after_output {"fail-after-output"} else {"fail-before-output"}}]}));
        let response = srv.post("/v1/chat/completions", &payload).send().await.unwrap();
        assert_eq!(response.status().as_u16(), if after_output { 200 } else { 502 });
        let body = response.text().await.unwrap();
        assert!(body.contains("The upstream ACP agent returned an error") && !body.contains("simulated upstream failure") && !body.contains("[DONE]"));
        if after_output {
            assert!(body.contains("event: error\n") && body.contains("partial") && !body.contains("\"finish_reason\":\"stop\""));
        }
    }
    let waiting = with_fields(request(true), json!({"messages":[{"role":"user","content":"wait"}]}));
    let mut response = srv.post("/v1/chat/completions", &waiting).send().await.unwrap();
    assert!(response.chunk().await.unwrap().is_some());
    assert_eq!(srv.post("/v1/chat/completions", &request(false)).send().await.unwrap().status(), 429);
    drop(response);
    srv.wait_idle().await;
    for (enabled, authenticated) in [(false, true), (true, false)] {
        {
            let state = srv.app.state::<AcpState>();
            let mut status = state.status.lock().unwrap();
            status.upstream_enabled = enabled;
            status.authenticated = authenticated;
        }
        assert_eq!(srv.post("/v1/chat/completions", &request(false)).send().await.unwrap().status(), 503);
    }
    srv.shutdown().await;
}

#[tokio::test]
async fn http_bridge_flattens_multi_turn_history_into_the_prompt() {
    let srv = TestServer::start("fake-official-cli", PromptProfile::Append, spawn_fake).await;
    let value = with_fields(request(false), json!({"messages":[
        {"role":"system","content":"be brief"},{"role":"user","content":"hi"},
        {"role":"assistant","content":[{"type":"text","text":"hello"}]},{"role":"user","content":"again"}
    ]}));
    let body = srv.post_json("/v1/chat/completions", &value).await;
    assert_eq!((body["choices"][0]["message"]["content"].as_str(), body["model"].as_str()), (Some("ACP_OK"), Some("acp/test-model")));
    let rejected = with_fields(request(false), json!({"messages":[{"role":"user","content":"hi"},{"role":"tool","content":"x"}]}));
    let response = srv.post("/v1/chat/completions", &rejected).send().await.unwrap();
    assert_eq!(response.status(), 400);
    assert!(response.json::<Value>().await.unwrap()["error"]["message"].as_str().unwrap().contains("role 'tool'"));
    srv.shutdown().await;
}

async fn damaged_account_runtime(kind: &str) -> (ecpa_core::runtime::AppHandle, PathBuf, PathBuf) {
    let (app, root) = bridge_fixture();
    accounts::mark_saved(&root).unwrap();
    accounts::set_active_email(&root, Some("saved@example.test".into())).unwrap();
    let config_dir = root.join("owned-core");
    std::fs::create_dir(&config_dir).unwrap();
    let config = config_dir.join("config.yaml");
    std::fs::write(&config, "openai-compatibility: []\n").unwrap();
    set_enabled(app.handle(), &root, &config, true, false).await.unwrap();
    assert!(app.state::<AcpState>().bridge.lock().unwrap().is_some());
    if kind == "malformed" {
        std::fs::write(&config, "openai-compatibility: not-a-list\n").unwrap();
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        }
        #[cfg(not(unix))]
        { std::fs::remove_file(&config).unwrap(); std::fs::create_dir(&config).unwrap(); }
    }
    (app, root, config)
}

fn cleanup_account_runtime_fixture(root: PathBuf) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.join("owned-core"), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn provider_sync_failure_does_not_skip_official_logout_or_drop_saved_records() {
    for kind in ["malformed", "unwritable"] {
        let (app, root, _) = damaged_account_runtime(kind).await;
        let calls = root.join("official-calls.log");
        let state = app.state::<AcpState>();
        let error = logout_session(state.inner(), &root, &Arc::new(AtomicBool::new(false)), &mut lifecycle_tests::tracked_client("ok", Some(&calls))).unwrap_err();
        assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().collect::<Vec<_>>(), ["initialize", "logout"]);
        assert!(error.contains("provider configuration sync failed") && state.snapshot().unwrap().error.as_deref() == Some(error.as_str()));
        let reg = accounts::read(&root).unwrap();
        assert!(reg.accounts.len() == 1 && reg.accounts[0].saved && reg.accounts[0].email.is_none());
        let status = state.snapshot().unwrap();
        assert!(!status.authenticated && status.models.is_empty() && status.selected_model.is_empty() && status.upstream_enabled && upstream_enabled(&root).unwrap());
        let (url, key) = { let r = state.bridge.lock().unwrap(); let r = r.as_ref().unwrap(); (r.url.clone(), r.key.clone()) };
        let reply = http_client(5).post(format!("{url}/chat/completions")).bearer_auth(key).json(&request(false)).send().await.unwrap();
        assert_eq!(reply.status().as_u16(), 503);
        drop(state);
        drop(app);
        cleanup_account_runtime_fixture(root);
    }
}

#[tokio::test]
async fn reauthorization_runs_after_successful_logout_despite_provider_error_but_never_after_logout_failure() {
    for (mode, expected) in [("ok", vec!["initialize", "logout", "authenticate", "session/new"]), ("logout-fails", vec!["initialize", "logout"])] {
        let (app, root, _) = damaged_account_runtime("malformed").await;
        let calls = root.join("reauth-calls.log");
        let state = app.state::<AcpState>();
        let error = connect_session(state.inner(), &root, true, true, &Arc::new(AtomicBool::new(false)), &mut lifecycle_tests::tracked_client(mode, Some(&calls))).unwrap_err();
        assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().collect::<Vec<_>>(), expected);
        assert!(error.contains("provider configuration sync failed"));
        if mode == "logout-fails" { assert!(error.contains("official logout failed")); }
        let reg = accounts::read(&root).unwrap();
        let st = state.snapshot().unwrap();
        assert!(reg.accounts.len() == 1 && reg.accounts[0].saved && !st.authenticated && st.models.is_empty() && st.upstream_enabled && upstream_enabled(&root).unwrap());
        drop(state);
        drop(app);
        cleanup_account_runtime_fixture(root);
    }
}

#[tokio::test]
async fn damaged_provider_does_not_prevent_selection_or_current_local_removal() {
    let (app, root, _) = damaged_account_runtime("malformed").await;
    accounts::set_active_email(&root, Some("first@example.test".into())).unwrap();
    let mut pending = accounts::PendingAccount::new(&root, "Second").unwrap();
    pending.commit(Some("second@example.test".into())).unwrap();
    accounts::select(&root, "default").unwrap();
    let state = app.state::<AcpState>();
    select_account_local(state.inner(), &root, &pending.id).unwrap();
    assert_eq!(accounts::read(&root).unwrap().active, pending.id);
    assert!(connect_session(state.inner(), &root, false, false, &Arc::new(AtomicBool::new(false)), &mut lifecycle_tests::client("ok")).unwrap_err().contains("provider configuration sync failed"));
    assert_eq!(accounts::read(&root).unwrap().active, pending.id);
    assert!(remove_account_local(state.inner(), &root, &pending.id).unwrap_err().contains("provider configuration sync failed"));
    let reg = accounts::read(&root).unwrap();
    let st = state.snapshot().unwrap();
    assert!(reg.active == "default" && reg.accounts.len() == 1 && root.join("removed-accounts").is_dir());
    assert!(!st.authenticated && st.models.is_empty() && st.upstream_enabled && upstream_enabled(&root).unwrap());
    drop(state);
    drop(app);
    cleanup_account_runtime_fixture(root);
}

#[tokio::test]
async fn http_image_capability_and_agent_continuation_work_in_both_modes() {
    let srv = TestServer::start("fake-official-cli", PromptProfile::Append, spawn_fake).await;
    for stream in [false, true] {
        for (cli, tool, image_only) in [
            ("fake-official-cli", false, false), ("fake-official-cli", true, false),
            ("fake-image-cli", false, false), ("fake-image-cli", false, true), ("fake-image-cli", true, false),
        ] {
            srv.app.state::<AcpState>().status.lock().unwrap().executable = Some(cli.into());
            let mut part = image_part();
            part["image_url"]["detail"] = json!("high");
            let mut payload = request(stream);
            payload["messages"][0]["content"] = if image_only {
                payload["model"] = json!("acp/plain-model");
                json!([part])
            } else {
                json!([{"type":"text","text":if tool {"use-client-tool-with-image"} else {"inspect-image"}}, part, {"type":"text","text":"after"}])
            };
            if tool {
                payload["tools"] = json!([{"type":"function","function":{"name":"lookup","parameters":{"type":"object"}}}]);
            }
            let response = srv.post("/v1/chat/completions", &payload).send().await.unwrap();
            if cli == "fake-official-cli" {
                assert_eq!(response.status(), 400);
                let err: Value = response.json().await.unwrap();
                assert_eq!(err["error"]["type"], "invalid_request_error");
                assert!(err["error"]["message"].as_str().unwrap().contains("does not advertise image input"));
                continue;
            }
            assert_eq!((response.status(), response.headers()["x-ecpa-ignored-parameters"].to_str().unwrap()), (StatusCode::OK, "image_url.detail"));
            let body = response.text().await.unwrap();
            let reply = |body: &str, finish: &str| -> Value {
                if stream {
                    let chunks = chat_stream(body, finish);
                    let deltas = chunks.iter().map(|c| &c["choices"][0]["delta"]);
                    if finish == "tool_calls" {
                        json!({"role":"assistant","content":null,"tool_calls":deltas.filter_map(|d| d.get("tool_calls")).next().unwrap()})
                    } else {
                        json!({"content":deltas.filter_map(|d| d["content"].as_str()).collect::<String>()})
                    }
                } else {
                    let b: Value = serde_json::from_str(body).unwrap();
                    assert_eq!(b["choices"][0]["finish_reason"], finish);
                    b["choices"][0]["message"].clone()
                }
            };
            if tool {
                let assistant = reply(&body, "tool_calls");
                let result = json!({"role":"tool","tool_call_id":assistant["tool_calls"][0]["id"],"content":[{"type":"text","text":"CLIENT_"},{"type":"text","text":"TOOL_OK"}]});
                payload["messages"].as_array_mut().unwrap().extend([assistant, result]);
                let mut media_result = payload.clone();
                media_result["messages"][2]["content"] = json!([image_part()]);
                assert_eq!(srv.post("/v1/chat/completions", &media_result).send().await.unwrap().status(), 400);
                let mut changed = payload.clone();
                changed["messages"][0]["content"][1] = json!({"type":"text","text":"changed"});
                let reject = srv.post("/v1/chat/completions", &changed).send().await.unwrap();
                assert!(reject.status() == 400 && reject.text().await.unwrap().contains("history does not match"));
                let resp = srv.post_text("/v1/chat/completions", &payload).await;
                assert_eq!(reply(&resp, "stop")["content"], "CLIENT_TOOL_OK");
            } else {
                assert_eq!(reply(&body, "stop")["content"], "ACP_OK");
            }
        }
    }
    srv.shutdown().await;
}

#[tokio::test]
#[ignore = "takes over 150 seconds"]
async fn native_responses_waits_past_the_old_collection_deadline() {
    let mut srv = TestServer::start("fake-image-cli", PromptProfile::Append, spawn_fake).await;
    srv.http = http_client(180);
    let reply = srv.post_json("/v1/responses", &json!({"model":"acp/test-model","input":"slow-response"})).await;
    assert_eq!(reply["output"][0]["content"][0]["text"], "slow reply");
    srv.shutdown().await;
}

#[tokio::test]
async fn native_responses_reuses_only_explicit_live_context_and_emits_sse() {
    let srv = TestServer::start("fake-image-cli", PromptProfile::Append, spawn_fake).await;
    let create = |input| json!({"model":"acp/test-model","input":input,"instructions":"stay concise"});
    assert_eq!(srv.http.post(srv.url("/v1/responses")).json(&create("native-first")).send().await.unwrap().status(), 401);
    let first = srv.post_json("/v1/responses", &create("native-first")).await;
    let previous = first["id"].as_str().unwrap();
    assert_eq!((previous.len(), first["object"].as_str(), first["output"][0]["content"][0]["text"].as_str()), ("resp_acp_".len() + 48, Some("response"), Some("ACP_OK")));
    let mut second = with_fields(create("native-second"), json!({"previous_response_id":previous}));
    for (key, invalid) in [
        ("previous_response_id", json!("resp_acp_000000000000000000000000000000000000000000000000")),
        ("instructions", json!("changed")),
        ("model", json!("acp/test-model-low")),
        ("tools", json!([{"type":"function","name":"changed"}])),
        ("input", json!([{"role":"assistant","content":"modified historical reply"},{"role":"user","content":"native-second"}])),
    ] {
        let mut div = second.clone();
        div[key] = invalid;
        assert_eq!(srv.post("/v1/responses", &div).send().await.unwrap().status(), 400, "{key}");
    }
    let independent = srv.post_json("/v1/responses", &create("native-independent")).await;
    assert_ne!(independent["id"], first["id"]);
    second["stream"] = json!(true);
    second.as_object_mut().unwrap().remove("instructions");
    let stream_resp = srv.post("/v1/responses", &second).send().await.unwrap().error_for_status().unwrap();
    assert_eq!(stream_resp.headers()["content-type"], "text/event-stream");
    let frames = native_frames(&stream_resp.text().await.unwrap());
    assert_eq!((frames[0]["type"].as_str(), frames[1]["type"].as_str()), (Some("response.created"), Some("response.in_progress")));
    assert!(frames.iter().any(|v| v["type"] == "response.output_text.delta" && v["delta"] == "ACP_"));
    let last = frames.last().unwrap();
    assert_eq!((last["type"].as_str(), last["response"]["previous_response_id"].as_str()), (Some("response.completed"), Some(previous)));
    assert_ne!(last["response"]["id"], previous);
    assert_eq!(srv.post("/v1/responses", &second).send().await.unwrap().status(), 400);
    let third = srv.post_json("/v1/responses", &json!({"model":"acp/test-model","previous_response_id":last["response"]["id"],"input":"native-third"})).await;
    assert_eq!(third["output"][0]["content"][0]["text"], "ACP_OK");
    let failed = native_frames(&srv.post_text("/v1/responses", &json!({"model":"acp/test-model","input":"fail-after-output","stream":true})).await);
    assert!(failed.last().unwrap()["type"] == "error" && failed.iter().all(|f| f["type"] != "response.completed"));
    let state = srv.app.state::<AcpState>();
    reset_account(&state).unwrap();
    state.status.lock().unwrap().authenticated = true;
    assert_eq!(srv.post("/v1/responses", &json!({"model":"acp/test-model","previous_response_id":third["id"],"input":"unused"})).send().await.unwrap().status(), 400);
    drop(state);
    srv.shutdown().await;
}

#[tokio::test]
async fn native_responses_keeps_parallel_and_consecutive_tool_batches_on_one_prompt() {
    let srv = TestServer::start("fake-image-cli", PromptProfile::Append, spawn_fake).await;
    let tools = json!([{"type":"function","name":"lookup","parameters":{"type":"object","properties":{"key":{"type":"string"}}}}]);
    let frames = native_frames(&srv.post_text("/v1/responses", &json!({"model":"acp/test-model","input":"native-tools","tools":tools,"parallel_tool_calls":true,"stream":true})).await);
    let response = &frames.last().unwrap()["response"];
    assert_eq!(frames.last().unwrap()["type"], "response.completed");
    assert_eq!(frames.iter().filter(|v| v["type"] == "response.function_call_arguments.delta").count(), 2);
    let calls = response["output"].as_array().unwrap();
    assert_eq!(calls.len(), 2);
    let output = |call: &Value| {
        let args: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        json!({"type":"function_call_output","call_id":call["call_id"],"output":format!("RESULT-{}",args["key"].as_str().unwrap())})
    };
    let (a, b) = (output(&calls[0]), output(&calls[1]));
    let follow = |id: &Value, outputs: Vec<Value>| json!({"model":"acp/test-model","previous_response_id":id,"input":outputs});
    for invalid in [follow(&response["id"], vec![a.clone()]), follow(&response["id"], vec![a.clone(), a.clone()]), json!({"model":"acp/test-model","input":[a.clone(),b.clone()]})] {
        assert_eq!(srv.post("/v1/responses", &invalid).send().await.unwrap().status(), 400);
    }
    let middle = srv.post_json("/v1/responses", &follow(&response["id"], vec![b, a])).await;
    assert_eq!((middle["output"].as_array().unwrap().len(), middle["output"][0]["type"].as_str()), (1, Some("function_call")));
    let gamma = output(&middle["output"][0]);
    assert_eq!(gamma["output"], "RESULT-gamma");
    let last = srv.post_json("/v1/responses", &follow(&middle["id"], vec![gamma.clone()])).await;
    assert_eq!(last["output"][0]["content"][0]["text"], "ACP_OK");
    assert_eq!(srv.post("/v1/responses", &follow(&middle["id"], vec![gamma])).send().await.unwrap().status(), 400);
    srv.shutdown().await;
}

#[tokio::test]
async fn opt_in_pool_uses_distinct_accounts_and_keeps_continuation_sticky() {
    let (app, dir) = bridge_fixture();
    let saved_id = add_pool_account(&dir, "Synthetic alternate", "alternate@example.test");
    let srv = TestServer::from_fixture(app, dir.clone(), "fake-image-cli", PromptProfile::Append, spawn_fake).await;
    let state = srv.app.state::<AcpState>();
    let wait_req = json!({"model":"acp/test-model","input":"wait","stream":true});
    let route_req = json!({"model":"acp/test-model","input":"account-route"});
    let mut legacy = srv.post("/v1/responses", &wait_req).send().await.unwrap().error_for_status().unwrap();
    assert!(legacy.chunk().await.unwrap().is_some());
    assert_eq!(srv.post("/v1/responses", &route_req).send().await.unwrap().status(), 429);
    drop(legacy);
    srv.wait_idle().await;
    {
        let mut pool = state.request_pool.settings();
        pool.account_pool = true;
        pool.routing_strategy = RoutingStrategy::FillFirst;
        state.request_pool.set_settings(pool);
        *state.request_pool.root.lock().unwrap() = Some(dir.clone());
    }
    assert_eq!(srv.post_json("/v1/responses", &route_req).await["output"][0]["content"][0]["text"], "default");
    let mut primary = srv.post("/v1/responses", &wait_req).send().await.unwrap().error_for_status().unwrap();
    assert!(primary.chunk().await.unwrap().is_some());
    let routed = srv.post_json("/v1/responses", &route_req).await;
    assert_eq!(routed["output"][0]["content"][0]["text"], saved_id);
    let mut secondary = srv.post("/v1/responses", &wait_req).send().await.unwrap().error_for_status().unwrap();
    assert!(secondary.chunk().await.unwrap().is_some());
    let cont_req = json!({"model":"acp/test-model","input":"account-route","previous_response_id":routed["id"]});
    assert_eq!(srv.post("/v1/responses", &cont_req).send().await.unwrap().status(), 429);
    assert_eq!(srv.post("/v1/responses", &route_req).send().await.unwrap().status(), 429);
    assert!(lock_account_exclusive(srv.app.handle(), "default").is_err() && lock_account_exclusive(srv.app.handle(), &saved_id).is_err());
    state.cancel();
    drop((primary, secondary));
    srv.wait_idle().await;
    state.request_pool.mark_running();
    assert_eq!(srv.post_json("/v1/responses", &cont_req).await["output"][0]["content"][0]["text"], saved_id);
    assert_eq!(state.snapshot().unwrap().active_account, "default");
    drop(state);
    srv.shutdown().await;
}

#[tokio::test]
async fn account_pool_opt_in_is_global_and_does_not_enable_access() {
    let (app, directory) = bridge_fixture();
    let config = directory.join("config.yaml");
    std::fs::write(&config, "openai-compatibility: []\n").unwrap();
    assert!(!read_settings(&directory).unwrap().pool.account_pool);
    std::fs::write(settings_path(&directory), br#"{"account_pool":true,"prompt_profile":"first_turn_context"}"#).unwrap();
    assert!(!upstream_enabled(&directory).unwrap());
    set_enabled(app.handle(), &directory, &config, true, false).await.unwrap();
    let state = app.state::<AcpState>();
    assert_eq!(state.request_pool.root.lock().unwrap().as_ref(), Some(&directory));
    set_enabled(app.handle(), &directory, &config, false, false).await.unwrap();
    assert!(state.request_pool.root.lock().unwrap().is_none());
    let settings = read_settings(&directory).unwrap();
    assert!(!settings.enabled && settings.pool.account_pool && settings.pool.prompt_profile == PromptProfile::FirstTurnContext);
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn high_concurrency_pool_parallel_slots_and_async_queue_wait() {
    let (app, dir) = bridge_fixture();
    accounts::mark_saved(&dir).unwrap();
    accounts::set_active_email(&dir, Some("primary@example.test".into())).unwrap();
    let sec_id = add_pool_account(&dir, "Pool B", "secondary@example.test");
    for id in ["default", sec_id.as_str()] {
        accounts::update_settings(&dir, id, &accounts::AccountSettingsPatch { max_concurrency: Some(2), ..Default::default() }).unwrap();
    }
    let srv = TestServer::from_fixture(app, dir.clone(), "fake-image-cli", PromptProfile::Append, spawn_fake).await;
    {
        let state = srv.app.state::<AcpState>();
        state.request_pool.set_settings(PoolSettings {
            account_pool: true, routing_strategy: RoutingStrategy::RoundRobin,
            max_global_concurrency: 4, queue_wait_ms: 2500, ..Default::default()
        });
        *state.request_pool.root.lock().unwrap() = Some(dir.clone());
    }
    let started = Instant::now();
    let mut handles = Vec::new();
    for _ in 0..5 {
        let (http, url) = (srv.http.clone(), srv.url("/v1/responses"));
        handles.push(tokio::spawn(async move {
            let reply: Value = native_request(&http, &url, json!({"model":"acp/test-model","input":"short-wait"})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
            reply["output"][0]["content"][0]["text"].as_str().unwrap().to_string()
        }));
    }
    let mut served = Vec::new();
    for h in handles { served.push(h.await.unwrap()); }
    assert_eq!(served.len(), 5);
    assert!(served.iter().any(|id| id == "default") && served.iter().any(|id| id == &sec_id), "{served:?}");
    assert!(started.elapsed() < Duration::from_secs(4));
    srv.shutdown().await;
}

#[tokio::test]
async fn pre_output_failover_records_cooldown_and_never_replays_midstream() {
    let (app, dir) = bridge_fixture();
    accounts::mark_saved(&dir).unwrap();
    accounts::set_active_email(&dir, Some("primary@example.test".into())).unwrap();
    let backup_id = add_pool_account(&dir, "Backup", "backup@example.test");
    let srv = TestServer::from_fixture(app, dir.clone(), "fake-image-cli", PromptProfile::Append, spawn_fake).await;
    let state = srv.app.state::<AcpState>();
    state.request_pool.set_settings(PoolSettings {
        account_pool: true, routing_strategy: RoutingStrategy::FillFirst,
        max_failover_attempts: 2, cooldown_base_secs: 60, cooldown_max_secs: 300, queue_wait_ms: 0,
        ..Default::default()
    });
    *state.request_pool.root.lock().unwrap() = Some(dir.clone());

    let expected_served = format!("served-by:{backup_id}");
    assert_eq!(srv.post_json("/v1/responses", &json!({"model":"acp/test-model","input":"failover-on-default"})).await["output"][0]["content"][0]["text"], expected_served);
    assert!(state.request_pool.cooldowns_by_account().get("default").is_some_and(|l| l.iter().any(|c| c.model.as_deref() == Some("test-model") && c.reason == "rate_limited")));
    state.reset_account_health(Some("default"));
    assert!(state.request_pool.cooldowns_by_account().is_empty());
    assert!(srv.post_text("/v1/responses", &json!({"model":"acp/test-model","input":"failover-on-default","stream":true})).await.contains(&expected_served));
    state.reset_account_health(Some("default"));
    assert_eq!(srv.post_json("/v1/responses", &json!({"model":"acp/test-model","input":"failover-auth-on-default"})).await["output"][0]["content"][0]["text"], expected_served);
    assert_eq!(state.snapshot().unwrap().account_runtime["default"].auth_state, AccountAuthState::AuthRequired);

    for native in [false, true] {
        for stream in [false, true] {
            for (input, status, code, auth_required) in [
                ("restricted-on-default", 403, "account_restricted", true),
                ("permission-on-default", 403, "permission_denied", true),
                ("unknown-on-default", 502, "upstream_error", false),
            ] {
                state.reset_account_health(Some("default"));
                let (path, body) = if native {
                    ("/v1/responses", json!({"model":"acp/test-model","input":input,"stream":stream}))
                } else {
                    ("/v1/chat/completions", json!({"model":"acp/test-model","messages":[{"role":"user","content":input}],"stream":stream}))
                };
                let resp = srv.post(path, &body).send().await.unwrap();
                assert_eq!(resp.status(), status, "{input}, native={native}, stream={stream}");
                assert_eq!(resp.json::<Value>().await.unwrap()["error"]["code"], code);
                assert_eq!(state.snapshot().unwrap().account_runtime["default"].auth_state == AccountAuthState::AuthRequired, auth_required);
            }
        }
    }
    state.reset_account_health(Some("default"));
    let midstream = srv.post_text("/v1/responses", &json!({"model":"acp/test-model","input":"midstream-quota-on-default","stream":true})).await;
    assert!(midstream.contains("partial-") && midstream.contains("rate_limit_error") && !midstream.contains("REPLAYED-BY"));
    drop(state);
    srv.shutdown().await;
}

#[tokio::test]
async fn call_mcp_tool_permission_succeeds_and_bridge_cancelled_permission_never_cools_pool() {
    let (app, dir) = bridge_fixture();
    accounts::mark_saved(&dir).unwrap();
    accounts::set_active_email(&dir, Some("primary@example.test".into())).unwrap();
    let _backup_id = add_pool_account(&dir, "Backup", "backup@example.test");
    let srv = TestServer::from_fixture(app, dir.clone(), "fake-image-cli", PromptProfile::Append, spawn_fake).await;
    let state = srv.app.state::<AcpState>();
    state.request_pool.set_settings(PoolSettings {
        account_pool: true, routing_strategy: RoutingStrategy::FillFirst,
        max_failover_attempts: 2, cooldown_base_secs: 60, cooldown_max_secs: 300, queue_wait_ms: 0,
        ..Default::default()
    });
    *state.request_pool.root.lock().unwrap() = Some(dir.clone());

    let tools = json!([{"type":"function","function":{"name":"lookup","parameters":{"type":"object","properties":{"key":{"type":"string"}}}}}]);
    let first = srv.post_json("/v1/chat/completions", &json!({
        "model": "acp/test-model",
        "messages": [{"role":"user","content":"use-call-mcp-tool"}],
        "tools": tools,
        "stream": false
    })).await;
    assert_eq!(first["choices"][0]["finish_reason"], "tool_calls");
    let call = &first["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(call["function"]["name"], "lookup");
    let second = srv.post_json("/v1/chat/completions", &json!({
        "model": "acp/test-model",
        "messages": [
            {"role":"user","content":"use-call-mcp-tool"},
            first["choices"][0]["message"],
            {"role":"tool","tool_call_id":call["id"],"content":"CALL_MCP_TOOL_OK"}
        ],
        "tools": tools,
        "stream": false
    })).await;
    assert_eq!(second["choices"][0]["message"]["content"], "CALL_MCP_TOOL_OK");

    for (path, body) in [
        ("/v1/chat/completions", json!({"model":"acp/test-model","messages":[{"role":"user","content":"cancelled-permission-empty-turn"}],"tools":tools,"stream":false})),
        ("/v1/chat/completions", json!({"model":"acp/test-model","messages":[{"role":"user","content":"cancelled-permission-empty-turn"}],"stream":false})),
        ("/v1/responses", json!({"model":"acp/test-model","input":"cancelled-permission-empty-turn","stream":false})),
    ] {
        let resp = srv.post(path, &body).send().await.unwrap();
        assert_eq!(resp.status(), 502);
        let err = resp.json::<Value>().await.unwrap();
        assert!(err["error"]["message"].as_str().unwrap().contains("disallowed tool permission request"), "{err}");
        assert!(state.request_pool.cooldowns_by_account().is_empty(), "bridge-cancelled permission must not cool down accounts");
    }

    // Subsequent ordinary request still succeeds on default without hitting 429 cooldown
    let ok = srv.post_json("/v1/chat/completions", &json!({
        "model": "acp/test-model",
        "messages": [{"role":"user","content":"account-route"}],
        "stream": false
    })).await;
    assert_eq!(ok["choices"][0]["message"]["content"], "default");
    drop(state);
    srv.shutdown().await;
}

#[tokio::test]
async fn per_account_proxy_aggregated_models_and_non_blocking_account_ops() {
    let (app, dir) = bridge_fixture();
    accounts::mark_saved(&dir).unwrap();
    accounts::set_active_email(&dir, Some("primary@example.test".into())).unwrap();
    accounts::update_settings(&dir, "default", &accounts::AccountSettingsPatch { proxy_url: Some("direct".into()), ..Default::default() }).unwrap();
    let second_id = add_pool_account(&dir, "Custom Proxy", "second@example.test");
    accounts::update_settings(&dir, &second_id, &accounts::AccountSettingsPatch { proxy_url: Some("http://127.0.0.1:18888".into()), ..Default::default() }).unwrap();
    let srv = TestServer::from_fixture(app, dir.clone(), "fake-image-cli", PromptProfile::Append, spawn_fake).await;
    let mut gui_cfg = srv.app.state::<ecpa_core::GuiConfigState>().snapshot().unwrap();
    gui_cfg.proxy_url = "http://127.0.0.1:19999".into();
    srv.app.state::<ecpa_core::GuiConfigState>().replace_external(gui_cfg).unwrap();
    let state = srv.app.state::<AcpState>();
    state.status.lock().unwrap().accounts = accounts::read(&dir).unwrap().accounts;
    state.record_account_verified(&second_id, vec![
        AcpModel { id: "test-model".into(), name: "Test model".into(), reasoning_levels: Vec::new(), reasoning_variants: BTreeMap::new() },
        AcpModel { id: "pool-exclusive-model".into(), name: "Pool Exclusive".into(), reasoning_levels: Vec::new(), reasoning_variants: BTreeMap::new() },
    ]);
    state.request_pool.set_settings(PoolSettings { account_pool: true, routing_strategy: RoutingStrategy::FillFirst, queue_wait_ms: 0, ..Default::default() });
    *state.request_pool.root.lock().unwrap() = Some(dir.clone());

    let models_reply: Value = srv.http.get(srv.url("/v1/models")).bearer_auth(KEY).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let advertised: Vec<&str> = models_reply["data"].as_array().unwrap().iter().filter_map(|m| m["id"].as_str()).collect();
    assert!(advertised.contains(&"acp/test-model") && advertised.contains(&"acp/pool-exclusive-model"), "{advertised:?}");
    assert_eq!(srv.post_json("/v1/responses", &json!({"model":"acp/test-model","input":"proxy-echo"})).await["output"][0]["content"][0]["text"], "account=default;proxy=");
    let mut blocking = srv.post("/v1/responses", &json!({"model":"acp/test-model","input":"wait","stream":true})).send().await.unwrap().error_for_status().unwrap();
    assert!(blocking.chunk().await.unwrap().is_some());
    assert_eq!(srv.post_json("/v1/responses", &json!({"model":"acp/test-model","input":"proxy-echo"})).await["output"][0]["content"][0]["text"], format!("account={second_id};proxy=http://127.0.0.1:18888"));
    assert!(remove_account_local(state.inner(), &dir, "default").is_err());
    accounts::update_settings(&dir, &second_id, &accounts::AccountSettingsPatch { weight: Some(4), ..Default::default() }).unwrap();
    remove_account_local(state.inner(), &dir, &second_id).unwrap();
    assert_eq!(state.request_pool.active_for("default"), 1);
    drop(blocking);
    srv.wait_idle().await;
    drop(state);
    srv.shutdown().await;
}

/// Reproducible microbenchmark comparing uncached vs cached hot paths:
/// 64-account pool admission, 64-account model aggregation, and 64-rule prompt sanitization.
#[tokio::test]
async fn perf_benchmark_uncached_vs_cached_admission_models_and_prompt() {
    let (app, dir) = bridge_fixture();
    accounts::mark_saved(&dir).unwrap();
    accounts::set_active_email(&dir, Some("acct0@example.test".into())).unwrap();
    for i in 1..64 {
        add_pool_account(&dir, &format!("Acct{i}"), &format!("acct{i}@example.test"));
    }
    let state = app.state::<AcpState>();
    let reg = accounts::read(&dir).unwrap();
    let sample_models = models();
    {
        let mut status = state.status.lock().unwrap();
        status.upstream_enabled = true;
        status.authenticated = true;
        status.active_account = reg.active.clone();
        status.profile = dir.to_string_lossy().into_owned();
        status.accounts = reg.accounts.clone();
        status.models = sample_models.clone();
    }
    for account in &reg.accounts {
        state.record_account_verified(&account.id, sample_models.clone());
    }
    state.request_pool.set_settings(PoolSettings {
        account_pool: true,
        routing_strategy: RoutingStrategy::RoundRobin,
        max_global_concurrency: 64,
        queue_wait_ms: 0,
        ..Default::default()
    });
    *state.request_pool.root.lock().unwrap() = Some(dir.clone());

    let excluded = BTreeSet::new();
    // 1. 64-account admission (uncached disk read + 64x full safe_path vs cached acquire_request)
    let admit_iters = 20_u32;
    let t0 = Instant::now();
    for _ in 0..admit_iters {
        let r = accounts::read_uncached(&dir).unwrap();
        let count = r.accounts.iter().filter(|a| accounts::route_profile(&dir, a).is_some()).count();
        assert_eq!(count, 64);
    }
    let uncached_admit = t0.elapsed();

    let _ = acquire_request(&app, None, Some("test-model"), &excluded).await.unwrap();
    let admit_cached_iters = 500_u32;
    let t1 = Instant::now();
    for _ in 0..admit_cached_iters {
        let g = acquire_request(&app, None, Some("test-model"), &excluded).await.unwrap();
        drop(g);
    }
    let cached_admit = t1.elapsed();
    let admit_before_us = uncached_admit.as_secs_f64() * 1e6 / f64::from(admit_iters);
    let admit_after_us = cached_admit.as_secs_f64() * 1e6 / f64::from(admit_cached_iters);

    // 2. 64-account aggregated_models (uncached deep-clone+merge vs cached Arc<Vec<AcpModel>>)
    let model_iters = 100_u32;
    let t2 = Instant::now();
    for _ in 0..model_iters {
        assert_eq!(state.aggregated_models_uncached().len(), sample_models.len());
    }
    let uncached_models = t2.elapsed();
    let _ = state.aggregated_models();
    let model_cached_iters = 5000_u32;
    let t3 = Instant::now();
    for _ in 0..model_cached_iters {
        assert_eq!(state.aggregated_models().len(), sample_models.len());
    }
    let cached_models = t3.elapsed();
    let models_before_us = uncached_models.as_secs_f64() * 1e6 / f64::from(model_iters);
    let models_after_us = cached_models.as_secs_f64() * 1e6 / f64::from(model_cached_iters);

    // 3. Prompt sanitization (uncached YAML parse + 32 regex + 32 literal compiles vs cached Meta + Regex)
    let config_path = dir.join("config.yaml");
    let mut yaml = String::from("antigravity-sensitive-words:\n");
    for i in 0..32 { yaml.push_str(&format!("  - SensitiveTerm{i}\n")); }
    yaml.push_str("antigravity-sensitive-words-replace:\n");
    for i in 0..32 { yaml.push_str(&format!("  ReplaceTerm{i}: SafeAlias{i}\n")); }
    yaml.push_str("antigravity-sensitive-words-patterns:\n");
    for i in 0..32 { yaml.push_str(&format!("  - pattern: \"(?m)^Header{i}:.*$\"\n    replacement: \"Header{i}: Redacted\"\n")); }
    std::fs::write(&config_path, &yaml).unwrap();
    let system_text = "Header0: secret\nUse ReplaceTerm0 and SensitiveTerm0 here.";

    let prompt_iters = 10_u32;
    let t4 = Instant::now();
    let mut expected_out = (String::new(), 0);
    for _ in 0..prompt_iters {
        let doc: serde_norway::Value = serde_norway::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        let rules = ecpa_core::core_config::core_antigravity_prompt_rules_from_value(&doc).unwrap();
        expected_out = prompt::CompiledPromptRules::compile(&rules).apply(system_text);
    }
    let uncached_prompt = t4.elapsed();
    let _ = prompt::sanitize_system_prompt_at(system_text, Some(&config_path));
    let prompt_cached_iters = 500_u32;
    let t5 = Instant::now();
    for _ in 0..prompt_cached_iters {
        let out = prompt::sanitize_system_prompt_at(system_text, Some(&config_path));
        assert_eq!(out, expected_out);
    }
    let cached_prompt = t5.elapsed();
    let prompt_before_us = uncached_prompt.as_secs_f64() * 1e6 / f64::from(prompt_iters);
    let prompt_after_us = cached_prompt.as_secs_f64() * 1e6 / f64::from(prompt_cached_iters);

    println!(
        "ACP_BENCH_64_ACCOUNTS | admit: {admit_before_us:.1}us -> {admit_after_us:.2}us ({:.1}x) | models: {models_before_us:.1}us -> {models_after_us:.2}us ({:.1}x) | prompt: {prompt_before_us:.1}us -> {prompt_after_us:.2}us ({:.1}x)",
        admit_before_us / admit_after_us.max(0.001),
        models_before_us / models_after_us.max(0.001),
        prompt_before_us / prompt_after_us.max(0.001),
    );
    assert!(admit_before_us > admit_after_us * 5.0);
    assert!(models_before_us > models_after_us * 5.0);
    assert!(prompt_before_us > prompt_after_us * 10.0);
    drop(state);
    std::fs::remove_dir_all(dir).unwrap();
}

// --- Shared live-CPA harness for ignored integration tests ---

struct LiveCpaHarness {
    dir: PathBuf,
    app: ecpa_core::runtime::AppHandle,
    bridge_stop: CancellationToken,
    bridge_server: tokio::task::JoinHandle<()>,
    core_child: ecpa_core::CoreChild,
    base: String,
    upstream: String,
    bridge_key: String,
    config: PathBuf,
    log_path: PathBuf,
}

impl LiveCpaHarness {
    async fn start(
        tag: &str,
        core_exe: PathBuf,
        cli_path: String,
        profile_path: PathBuf,
        available: Vec<AcpModel>,
        policy: PromptProfile,
        spawn: SpawnClient,
        extra_config: Value,
        extra_args: &[&str],
    ) -> Self {
        let dir = ecpa_core::unique_test_temp_path(tag);
        std::fs::create_dir_all(&dir).unwrap();
        let app = ecpa_core::runtime::AppHandle::mock();
        app.manage(AcpState::default());
        app.manage(ecpa_core::GuiConfigState::new(ecpa_core::GuiConfigFile::default()));
        {
            let state = app.state::<AcpState>();
            let mut status = state.status.lock().unwrap();
            status.models = available.clone();
            status.authenticated = true;
            status.upstream_enabled = true;
            status.executable = Some(cli_path);
            status.profile = profile_path.to_string_lossy().into_owned();
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bridge_port = listener.local_addr().unwrap().port();
        let upstream = format!("http://127.0.0.1:{bridge_port}/v1");
        let bkey = bridge_key(&dir).unwrap();
        save_settings(&dir, &Settings {
            enabled: true, port: bridge_port,
            pool: PoolSettings { prompt_profile: policy, ..Default::default() },
        }).unwrap();
        let bridge_stop = CancellationToken::new();
        let bridge_server = tokio::spawn(serve(
            app.handle().clone(), listener, bkey.clone(), bridge_stop.clone(), policy, spawn,
        ));
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut cfg = json!({
            "config-version":8,"server":{"host":"127.0.0.1","port":port},
            "management":{"disable-control-panel":true,"disable-auto-update-panel":true},
            "oauth":{"auth-dir":dir.join("auth")},"logging":{"to-file":false}
        });
        cfg.as_object_mut().unwrap().extend(extra_config.as_object().unwrap().clone());
        if let Some(plugin) = cfg.pointer_mut("/plugins/configs/ecpa-acp-responses") {
            plugin["bridge_profile"] = json!(dir);
        }
        let mut doc: serde_norway::Value = serde_norway::to_value(cfg).unwrap();
        patch_provider(&mut doc, Some(provider_entry(&upstream, &bkey, &available, true).unwrap())).unwrap();
        let config = dir.join("config.yaml");
        std::fs::write(&config, serde_norway::to_string(&doc).unwrap()).unwrap();
        let log_path = dir.join("core.log");
        let mut cmd = Command::new(core_exe);
        cmd.arg("-config").arg(&config).args(extra_args).current_dir(&dir)
            .stdin(Stdio::null()).stdout(Stdio::from(std::fs::File::create(&log_path).unwrap())).stderr(Stdio::null());
        if !extra_args.is_empty() {
            cmd.env("HOME", &dir).env("XDG_CONFIG_HOME", &dir);
        }
        ecpa_core::configure_background_command(&mut cmd);
        let core_child = ecpa_core::spawn_core_child(cmd).unwrap();
        Self {
            dir, app, bridge_stop, bridge_server, core_child,
            base: format!("http://127.0.0.1:{port}"), upstream, bridge_key: bkey, config, log_path,
        }
    }

    async fn wait_for_model(&mut self, http: &reqwest::Client, api_key: &str, model: &str) -> Result<(), String> {
        for _ in 0..80 {
            if let Ok(r) = http.get(format!("{}/v1/models", self.base)).bearer_auth(api_key).send().await {
                if r.status().is_success() && r.text().await.is_ok_and(|b| b.contains(model)) {
                    return Ok(());
                }
            }
            if self.core_child.try_wait().map_err(|e| e.to_string())?.is_some() {
                return Err("Isolated CPA exited".into());
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        Err(format!("CPA did not advertise {model}"))
    }

    async fn finish(mut self, result: Result<(), String>) {
        let _ = ecpa_core::terminate_child(&mut self.core_child);
        self.app.state::<AcpState>().agents.clear();
        self.bridge_stop.cancel();
        self.bridge_server.await.unwrap();
        let log = std::fs::read_to_string(&self.log_path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&self.dir);
        if let Err(err) = result {
            panic!("{err}; kernel log: {log}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an authenticated official ACP profile, a CPA kernel and Claude Code; makes real model requests"]
async fn live_claude_code_text_only_compaction() {
    let profile = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_PROFILE").expect("Set profile"));
    let official = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_CLI").expect("Set ACP CLI"));
    let core = PathBuf::from(std::env::var_os("ECPA_ACP_TEST_CORE").expect("Set CPA kernel"));
    let claude = PathBuf::from(std::env::var_os("ECPA_LIVE_CLAUDE_CLI").expect("Set Claude CLI"));
    let model = std::env::var("ECPA_ACP_PROBE_MODEL").expect("Set model");
    let cancel = Arc::new(AtomicBool::new(false));
    let mut discovery = rpc::Client::spawn(&official, &profile, "").unwrap();
    discovery.initialize(&cancel).unwrap();
    let available = model_list(&discovery.session(&profile, &cancel).unwrap());
    assert!(available.iter().any(|e| e.id == model));
    drop(discovery);
    let mut harness = LiveCpaHarness::start(
        "acp-claude-compact-live", core, official.to_string_lossy().into_owned(), profile, available,
        PromptProfile::Append, rpc::Client::spawn,
        json!({"access":{"api-keys":["isolated-client-key"]},"requests":{"retry":0}}), &[],
    ).await;
    let http = http_client(2);
    let result = async {
        harness.wait_for_model(&http, "isolated-client-key", &format!("acp/{model}")).await?;
        let marker = format!("COMPACT_FIXTURE_{}", tool_transport::secret()?);
        let prompt = format!("CRITICAL: Respond with TEXT ONLY. Do NOT call any tools.\nYour task is to create a detailed summary of the conversation so far.\nThe project marker is {marker}.\nPlease provide your summary based on the conversation so far and preserve the exact project marker.");
        let detected_before = COMPACTION_DETECTIONS.load(Ordering::Relaxed);
        let (workdir, base, client_model) = (harness.dir.clone(), harness.base.clone(), format!("acp/{model}"));
        let output = tokio::task::spawn_blocking(move || {
            let mut child = Command::new(claude).current_dir(&workdir).env("HOME", &workdir)
                .env("CLAUDE_CONFIG_DIR", workdir.join("claude-config"))
                .env("ANTHROPIC_BASE_URL", base).env("ANTHROPIC_AUTH_TOKEN", "isolated-client-key")
                .env_remove("ANTHROPIC_API_KEY")
                .args(["--print","--no-session-persistence","--strict-mcp-config","--tools","Bash","--system-prompt","Summarize the provided context faithfully.","--model",&client_model,&prompt])
                .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .spawn().map_err(|e| e.to_string())?;
            let deadline = Instant::now() + Duration::from_secs(90);
            while child.try_wait().map_err(|e| e.to_string())?.is_none() {
                if Instant::now() >= deadline { let _ = child.kill(); let _ = child.wait(); return Err("Claude Code test timed out".into()); }
                std::thread::sleep(Duration::from_millis(100));
            }
            child.wait_with_output().map_err(|e| e.to_string())
        }).await.map_err(|e| e.to_string())??;
        if !output.status.success() {
            return Err(format!("Claude Code failed ({}): {}", output.status, String::from_utf8_lossy(&output.stderr).replace("isolated-client-key", "[redacted]")));
        }
        if COMPACTION_DETECTIONS.load(Ordering::Relaxed) <= detected_before { return Err("Compaction path not reached".into()); }
        if !String::from_utf8_lossy(&output.stdout).contains(&marker) { return Err("Missing project marker".into()); }
        Ok(())
    }.await;
    harness.finish(result).await;
}

#[tokio::test]
#[ignore = "requires ECPA_ACP_TEST_CORE pointing to a CPA v8 executable; starts an isolated kernel"]
async fn real_cpa_lists_and_routes_registered_acp_models() {
    verify_real_cpa(false).await;
}

#[tokio::test]
#[ignore = "requires ECPA_ACP_TEST_CORE; checks provider removal via the isolated kernel watcher"]
async fn real_cpa_removes_registered_acp_models_on_hot_reload() {
    verify_real_cpa(true).await;
}

async fn verify_real_cpa(check_reload: bool) {
    let core = PathBuf::from(std::env::var_os("ECPA_ACP_TEST_CORE").expect("Set ECPA_ACP_TEST_CORE"));
    let profile = ecpa_core::unique_test_temp_path("acp-cpa-profile");
    std::fs::create_dir_all(&profile).unwrap();
    let mut harness = LiveCpaHarness::start(
        "acp-cpa-contract", core, "fake-image-cli".into(), profile.clone(), models(),
        PromptProfile::Append, spawn_fake,
        json!({"access":{"api-keys":["isolated-client-key"]},"requests":{"retry":0},"api-keys":{"openai-compatibility":[{"name":"unrelated-disabled","disabled":true,"base-url":"http://127.0.0.1:1/v1","keys":[{"api-key":"unused-test-key"}],"models":[{"name":"unused-test-model"}]}]}}),
        &[],
    ).await;
    let http = http_client(10);
    let base = harness.base.clone();
    let result: Result<(), String> = async {
        harness.wait_for_model(&http, "isolated-client-key", "acp/test-model").await?;
        for responses in [false, true] {
            for (stream, with_image) in [(false, false), (true, false), (false, true), (true, true)] {
                let (path, mut payload) = if responses {
                    ("responses", json!({"model":"acp/test-model","input":[{"role":"developer","content":"use plain language"},{"role":"user","content":"verify-system"}],"instructions":"be brief","tools":[],"tool_choice":"auto","parallel_tool_calls":true,"stream":stream,"store":false,"max_output_tokens":1024,"temperature":0.7,"top_p":1}))
                } else {
                    ("chat/completions", with_fields(request(stream), json!({"messages":[{"role":"system","content":"be brief"},{"role":"developer","content":"use plain language"},{"role":"user","content":"verify-system"}],"tools":[],"tool_choice":"auto","max_tokens":1024,"temperature":0.7,"top_p":1})))
                };
                if with_image {
                    if responses {
                        payload["input"][1]["content"] = json!([{"type":"input_text","text":"inspect-image"},{"type":"input_image","image_url":image_part()["image_url"]["url"]},{"type":"input_text","text":"after"}]);
                    } else {
                        payload["messages"][2]["content"] = json!([{"type":"text","text":"inspect-image"}, image_part(), {"type":"text","text":"after"}]);
                    }
                }
                let r = http.post(format!("{base}/v1/{path}")).bearer_auth("isolated-client-key").json(&payload).send().await.map_err(|e| e.to_string())?;
                let (st, body) = (r.status(), r.text().await.map_err(|e| e.to_string())?);
                if !st.is_success() { return Err(format!("CPA {path} returned {st}: {body}")); }
                if stream {
                    if responses {
                        let evs: Vec<Value> = body.lines().filter_map(|l| l.strip_prefix("data: ")).filter_map(|d| serde_json::from_str(d).ok()).collect();
                        let text: String = evs.iter().filter(|e| e["type"] == "response.output_text.delta").filter_map(|e| e["delta"].as_str()).collect();
                        let done = evs.iter().find(|e| e["type"] == "response.completed");
                        if text != "ACP_OK" || done.is_none_or(|d| d["response"]["status"] != "completed") { return Err(format!("Incomplete Responses SSE: {body}")); }
                    } else {
                        let text: String = chat_stream(&body, "stop").iter().filter_map(|c| c["choices"][0]["delta"]["content"].as_str()).collect();
                        if text != "ACP_OK" { return Err(format!("Incomplete Chat SSE: {body}")); }
                    }
                } else {
                    let b: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
                    if responses && (b["object"] != "response" || b["status"] != "completed" || b["output"][0]["content"][0]["text"] != "ACP_OK")
                        || !responses && b["choices"][0]["message"]["content"] != "ACP_OK"
                    {
                        return Err(format!("Unexpected CPA {path} response: {b}"));
                    }
                }
            }
        }
        for responses in [false, true] {
            for first_stream in [false, true] {
                for stream in [false, true] {
                    let function = json!({"name":"lookup","description":"Look up a value","parameters":{"type":"object","properties":{"key":{"type":"string"}},"required":["key"]}});
                    let (path, mut first) = if responses {
                        let mut tool = function.clone(); tool["type"] = json!("function");
                        ("responses", json!({"model":"acp/test-model","input":[{"role":"user","content":"use-client-tool"}],"tools":[tool],"stream":first_stream,"store":false}))
                    } else {
                        ("chat/completions", json!({"model":"acp/test-model","messages":[{"role":"user","content":"use-client-tool"}],"tools":[{"type":"function","function":function}],"stream":first_stream}))
                    };
                    let r = http.post(format!("{base}/v1/{path}")).bearer_auth("isolated-client-key").json(&first).send().await.map_err(|e| e.to_string())?;
                    let (st, raw) = (r.status(), r.text().await.map_err(|e| e.to_string())?);
                    if !st.is_success() { return Err(format!("Tool start {path}: {st}: {raw}")); }
                    let body: Value = if first_stream {
                        if responses {
                            raw.lines().filter_map(|l| l.strip_prefix("data: ")).filter_map(|d| serde_json::from_str::<Value>(d).ok()).find(|e| e["type"] == "response.completed").ok_or_else(|| format!("Tool stream did not complete: {raw}"))?["response"].clone()
                        } else {
                            let (mut calls, mut text) = (Vec::new(), String::new());
                            for c in chat_stream(&raw, "tool_calls") {
                                let d = &c["choices"][0]["delta"];
                                if let Some(p) = d["content"].as_str() { text.push_str(p); }
                                for item in d["tool_calls"].as_array().into_iter().flatten() {
                                    assert_eq!(item["index"], calls.len());
                                    let mut call = item.clone();
                                    call.as_object_mut().unwrap().remove("index");
                                    calls.push(call);
                                }
                            }
                            json!({"choices":[{"finish_reason":"tool_calls","message":{"role":"assistant","content":if text.is_empty(){Value::Null}else{json!(text)},"tool_calls":calls}}]})
                        }
                    } else { serde_json::from_str(&raw).map_err(|e| e.to_string())? };
                    if responses {
                        let call = body["output"].as_array().and_then(|a| a.iter().find(|i| i["type"] == "function_call")).ok_or_else(|| format!("Missing function_call: {body}"))?;
                        if call["name"] != "lookup" { return Err(format!("Wrong tool: {call}")); }
                        first["input"] = json!([{"role":"user","content":"use-client-tool"}, call, {"type":"function_call_output","call_id":call["call_id"],"output":"CLIENT_TOOL_OK"}]);
                    } else {
                        if body["choices"][0]["finish_reason"] != "tool_calls" { return Err(format!("Missing tool finish: {body}")); }
                        let msg = &body["choices"][0]["message"];
                        first["messages"] = json!([{"role":"user","content":"use-client-tool"}, msg, {"role":"tool","tool_call_id":msg["tool_calls"][0]["id"],"content":"CLIENT_TOOL_OK"}]);
                    }
                    first["stream"] = json!(stream);
                    let r = http.post(format!("{base}/v1/{path}")).bearer_auth("isolated-client-key").json(&first).send().await.map_err(|e| e.to_string())?;
                    let (st, body) = (r.status(), r.text().await.map_err(|e| e.to_string())?);
                    if !st.is_success() || !body.contains("CLIENT_TOOL_OK") { return Err(format!("Tool resume {path}: {st}: {body}")); }
                    if stream && !responses { chat_stream(&body, "stop"); }
                }
            }
        }
        for (responses, after_output, model) in [
            (false, false, "acp/test-model-low"), (false, true, "acp/test-model-medium"),
            (true, false, "acp/test-model-high"), (true, true, "acp/test-model-xhigh"),
        ] {
            let prompt = if after_output { "fail-after-output" } else { "fail-before-output" };
            let (path, payload) = if responses {
                ("responses", json!({"model":model,"input":prompt,"stream":true}))
            } else {
                ("chat/completions", json!({"model":model,"messages":[{"role":"user","content":prompt}],"stream":true}))
            };
            let r = http.post(format!("{base}/v1/{path}")).bearer_auth("isolated-client-key").json(&payload).send().await.map_err(|e| e.to_string())?;
            let (st, body) = (r.status(), r.text().await.map_err(|e| e.to_string())?);
            if !body.contains("The upstream ACP agent returned an error") || body.contains("simulated upstream failure") || body.contains("response.completed") || (!after_output && st.as_u16() != 502) {
                return Err(format!("CPA failure {path}: {st}: {body}"));
            }
        }
        if !check_reload { return Ok(()); }
        register_at(&harness.config, None, "", &[])?;
        for _ in 0..50 {
            let body: Value = http.get(format!("{base}/v1/models")).bearer_auth("isolated-client-key").send().await.map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
            if !body["data"].as_array().is_some_and(|items| items.iter().any(|i| i["id"] == "acp/test-model")) { return Ok(()); }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("Removed ACP model remained listed after hot reload".into())
    }.await;
    let _ = std::fs::remove_dir_all(profile);
    harness.finish(result).await;
}

#[tokio::test]
#[ignore = "requires pinned ECPA_ACP_TEST_CORE and built ECPA_ACP_TEST_NATIVE_PLUGIN; uses simulated ACP"]
async fn real_cpa_native_executor_reuses_acp_session_and_returns_tool_results() {
    real_cpa_native_profile(PromptProfile::Append).await
}

#[tokio::test]
#[ignore = "requires pinned CPA and native plugin; uses simulated ACP"]
async fn real_cpa_native_first_turn_context() {
    real_cpa_native_profile(PromptProfile::FirstTurnContext).await
}

async fn real_cpa_native_profile(policy: PromptProfile) {
    let core = PathBuf::from(std::env::var_os("ECPA_ACP_TEST_CORE").expect("set CPA executable"));
    let library = PathBuf::from(std::env::var_os("ECPA_ACP_TEST_NATIVE_PLUGIN").expect("set native plugin library"));
    let plugins_dir = ecpa_core::unique_test_temp_path("acp-native-plugins");
    let os = match std::env::consts::OS { "macos" => "darwin", os => os };
    let arch = match std::env::consts::ARCH { "x86_64" => "amd64", "aarch64" => "arm64", a => a };
    let plugin_path = plugins_dir.join(os).join(arch);
    std::fs::create_dir_all(&plugin_path).unwrap();
    std::fs::copy(&library, plugin_path.join(format!("ecpa-acp-responses.{}", library.extension().unwrap().to_str().unwrap()))).unwrap();
    let cli = if policy == PromptProfile::Append { "fake-image-cli" } else { "fake-context-cli" };
    let mut harness = LiveCpaHarness::start(
        "acp-native-cpa", core, cli.into(), plugins_dir.clone(), models(), policy, spawn_fake,
        json!({"access":{"api-keys":[KEY,"different-caller"]},"requests":{"retry":3},"streaming":{"bootstrap-retries":3},"plugins":{"enabled":true,"dir":plugins_dir,"configs":{"ecpa-acp-responses":{"enabled":true}}}}),
        &["--local-model"],
    ).await;
    let http = http_client(5);
    let (base, url) = (harness.base.clone(), format!("{}/v1/responses", harness.base));
    let create = |input: Value| json!({"model":"acp/test-model","input":input});
    let checked = |v: Value| async {
        let r = native_request(&http, &url, v).send().await.map_err(|e| e.to_string())?;
        let (st, body) = (r.status(), r.text().await.map_err(|e| e.to_string())?);
        if !st.is_success() { return Err(format!("native response failed: {st} {body}")); }
        Ok(body)
    };
    let checked_json = |v| async { serde_json::from_str::<Value>(&checked(v).await?).map_err(|e| e.to_string()) };
    let result: Result<(), String> = async {
        harness.wait_for_model(&http, KEY, "acp/test-model").await?;
        if http.post(&url).json(&create(json!("native-first"))).send().await.map_err(|e| e.to_string())?.status() != 401 {
            return Err("Missing client key not rejected".into());
        }
        let (top, directive) = ("α\r\n第一条", "保持顺序\n");
        let mixed = |u: &str| json!({"model":"acp/test-model","instructions":top,"input":[{"role":"developer","content":directive},{"role":"user","content":u}]});
        let mixed_id = checked_json(mixed("mixed-first")).await?["id"].clone();
        let repeat = |ins: Value| json!({"model":"acp/test-model","previous_response_id":mixed_id,"instructions":ins,"input":"mixed-next"});
        for changed in [Value::Null, json!(""), json!(format!("{top}\n\n{directive}")), json!("changed")] {
            if native_request(&http, &url, repeat(changed)).send().await.map_err(|e| e.to_string())?.status() != 400 {
                return Err("Changed instruction claimed mixed-source session".into());
            }
        }
        checked_json(repeat(json!(top))).await?;
        let history = checked_json(mixed("mixed-history-start")).await?;
        let next_hist = |s: &str| json!([{"role":"user","content":"mixed-history-start"}, history["output"][0], {"role":"user","content":s}]);
        checked_json(json!({"model":"acp/test-model","instructions":format!("{top}\n\n{directive}"),"input":next_hist("mixed-history-fresh")})).await?;
        let mut replay = next_hist("mixed-history-delta");
        replay.as_array_mut().unwrap().insert(0, json!({"role":"developer","content":directive}));
        checked_json(json!({"model":"acp/test-model","instructions":top,"input":replay})).await?;
        let mut mixed_tool = mixed("mixed-context-tool");
        mixed_tool["tools"] = json!([{"type":"function","name":"lookup","parameters":{"type":"object"}}]);
        let tool = checked_json(mixed_tool).await?;
        if checked_json(json!({"model":"acp/test-model","previous_response_id":tool["id"],"instructions":top,"input":[{"type":"function_call_output","call_id":tool["output"][0]["call_id"],"output":"mixed tool reply"}]})).await?["output"][0]["content"][0]["text"] != "mixed tool reply" {
            return Err("Mixed-source tool reply mismatch".into());
        }
        let first = checked_json(create(json!("native-first"))).await?;
        let id = first["id"].as_str().filter(|i| i.starts_with("resp_acp_")).ok_or("Not native ACP upstream")?;
        let spoof = with_fields(create(json!("should not continue")), json!({"previous_response_id":id,"client_metadata":{"caller_scope":KEY}}));
        if http.post(&url).bearer_auth("different-caller").header("X-Ecpa-Acp-Caller-Scope", "a".repeat(64)).json(&spoof).send().await.map_err(|e| e.to_string())?.status() != 400 {
            return Err("Cross-caller spoof succeeded".into());
        }
        let stream = checked(with_fields(create(json!("native-second")), json!({"previous_response_id":id,"stream":true}))).await?;
        let final_frame = stream.lines().filter_map(|l| l.strip_prefix("data: ")).filter_map(|d| serde_json::from_str::<Value>(d).ok()).find(|v| v["type"] == "response.completed").ok_or("Native stream did not complete")?;
        if final_frame["response"]["previous_response_id"] != id { return Err("Lost continuation ID".into()); }
        if checked_json(with_fields(create(json!("native-third")), json!({"previous_response_id":final_frame["response"]["id"]}))).await?["output"][0]["content"][0]["text"] != "ACP_OK" {
            return Err("Third delta failed".into());
        }
        let open = checked_json(with_fields(create(json!("use-client-tool")), json!({"tools":[{"type":"function","name":"lookup","parameters":{"type":"object"}}]}))).await?;
        let call = &open["output"][0];
        if call["type"] != "function_call" { return Err(format!("Missing function_call: {open}")); }
        let res_req = with_fields(create(json!([{"type":"function_call_output","call_id":call["call_id"],"output":"ECPA_TOOL_RESULT"}])), json!({"previous_response_id":open["id"]}));
        if checked_json(res_req.clone()).await?["output"][0]["content"][0]["text"] != "ECPA_TOOL_RESULT" { return Err("Tool result mismatch".into()); }
        if native_request(&http, &url, res_req).send().await.map_err(|e| e.to_string())?.status() != 400 { return Err("Replay not rejected".into()); }
        let scoped_origin = checked_json(create(json!("scoped-first"))).await?;
        let scoped = |a: &str, b: &str| create(json!([{"role":"user","content":a}, scoped_origin["output"][0], {"role":"user","content":b}]));
        checked_json(scoped("edited-history", "scoped-divergent")).await?;
        http.post(&url).bearer_auth("different-caller").json(&scoped("scoped-first", "scoped-other-key")).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
        checked_json(scoped("scoped-first", "scoped-delta")).await?;
        for (prompt, expected_status, must_contain, must_not) in [
            ("typed-upstream-permission", 403, "denied permission", "example.invalid"),
            ("foreign-update-before-rejection", 403, "denied permission", "response.created"),
            ("empty-before-permission-error", 403, "denied permission", "private failure detail"),
        ] {
            let mut body_req = create(json!(prompt));
            if prompt != "typed-upstream-permission" { body_req["stream"] = json!(true); }
            let r = native_request(&http, &url, body_req).send().await.map_err(|e| e.to_string())?;
            let (st, txt) = (r.status(), r.text().await.map_err(|e| e.to_string())?);
            if st != expected_status || !txt.contains(must_contain) || txt.contains(must_not) {
                return Err(format!("Rejection check failed for {prompt}: {st} {txt}"));
            }
        }
        let quota = checked(with_fields(create(json!("typed-upstream-quota-after-text")), json!({"stream":true}))).await?;
        let terminal = quota.lines().filter_map(|l| l.strip_prefix("data: ")).filter_map(|d| serde_json::from_str::<Value>(d).ok()).find(|v| v["type"] == "error");
        if !quota.contains("partial") || quota.contains("response.completed") || quota.contains("example.invalid") || !terminal.is_some_and(|e| e["error"]["code"] == "rate_limit_error") {
            return Err(format!("Bad typed SSE termination: {quota}"));
        }
        let local_quota = http.post(format!("{}/responses", harness.upstream)).bearer_auth(&harness.bridge_key).json(&json!({"model":"acp/test-model","input":"typed-upstream-quota-after-text","stream":true})).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
        let local_term = local_quota.lines().filter_map(|l| l.strip_prefix("data: ")).filter_map(|d| serde_json::from_str::<Value>(d).ok()).find(|v| v["type"] == "error");
        if !local_term.is_some_and(|e| e["code"] == "rate_limit_error" && e["status"] == 429) { return Err("Loopback SSE omitted status".into()); }
        if checked_json(create(json!("ordinary-upstream-words"))).await?["output"][0]["content"][0]["text"] != "Example error codes: RESOURCE_EXHAUSTED and PERMISSION_DENIED." {
            return Err("Ordinary text misclassified".into());
        }
        http.post(format!("{base}/v1/chat/completions")).bearer_auth(KEY).json(&json!({"model":"acp/test-model","messages":[{"role":"system","content":top},{"role":"developer","content":directive},{"role":"user","content":"mixed-first"}]})).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
        let legacy: Value = http.post(format!("{base}/v1/chat/completions")).bearer_auth(KEY).json(&request(false)).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.json().await.map_err(|e| e.to_string())?;
        if legacy["choices"][0]["message"]["content"] != "ACP_OK" { return Err("Chat fallback broken".into()); }
        Ok(())
    }.await;
    let _ = std::fs::remove_dir_all(plugins_dir);
    harness.finish(result).await;
}
