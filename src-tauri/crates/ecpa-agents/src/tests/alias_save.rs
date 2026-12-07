use super::support::*;
use super::*;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const CURRENT: &str = "oauth-model-alias:\n  codex:\n    - name: gpt-test\n      alias: my-alias\n      fork: true\npayload:\n  override:\n    - models: [{name: my-alias, protocol: codex}]\n      params: {reasoning.effort: high}\n";
const ACP_CURRENT: &str = "openai-compatibility:\n  - name: ecpa-antigravity-acp\n    base-url: http://127.0.0.1:1/v1\n    proxy-url: direct\n    disabled: false\n    api-key-entries: [{api-key: test-bridge-key}]\n    models: [{name: acp/gemini-3.8-flash-high}]\n";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure { None, YamlBeforeWrite, SecondYamlBeforeWrite, YamlAfterWrite, OauthAfterWrite, Rollback, ForeignChange }

fn legacy_family(provider: &str) -> &'static str {
    V8_PROVIDER_FAMILIES.iter().find_map(|(l, p)| (*p == provider).then_some(*l)).unwrap()
}

fn without_models(v: &Value) -> Value {
    let mut copy = v.clone();
    copy.as_object_mut().unwrap().remove("models");
    copy
}

fn read_http_request(stream: &mut TcpStream) -> (String, String, Vec<u8>) {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let (mut bytes, mut buf) = (Vec::new(), [0; 2048]);
    let (header_end, content_length) = loop {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&buf[..n]);
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let len = String::from_utf8_lossy(&bytes[..end]).lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse().unwrap())
            }).unwrap_or(0);
            break (end + 4, len);
        }
    };
    while bytes.len() < header_end + content_length {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&buf[..n]);
    }
    let header = String::from_utf8_lossy(&bytes[..header_end]);
    let mut parts = header.lines().next().unwrap().split_whitespace();
    (parts.next().unwrap().into(), parts.next().unwrap().into(), bytes[header_end..header_end + content_length].to_vec())
}

fn v8_yaml_from_legacy_json(legacy: &Value) -> String {
    let mut root = legacy.as_object().unwrap().clone();
    root.insert("config-version".into(), json!(8));
    for (src, parent, dst) in [("api-keys", "access", "api-keys"), ("oauth-model-alias", "oauth", "model-alias"), ("payload", "requests", "payload")] {
        if let Some(val) = root.remove(src) {
            root.entry(parent).or_insert_with(|| json!({}))[dst] = val;
        }
    }
    let upstreams = V8_PROVIDER_FAMILIES.iter().map(|(l, p)| {
        let recs: serde_norway::Value = serde_json::from_value(root.remove(*l).unwrap_or_else(|| json!([]))).unwrap();
        ((*p).into(), serde_json::to_value(group_legacy_provider_records(p, &recs).unwrap()).unwrap())
    }).collect();
    root.insert("api-keys".into(), Value::Object(upstreams));
    serde_norway::to_string(&Value::Object(root)).unwrap()
}

fn handle_mock_request(
    persisted: &mut Value, failure: Failure, v8: bool, oauth_writes: &mut usize, yaml_writes: &mut usize,
    method: &str, path: &str, body: &[u8],
) -> (&'static str, String) {
    if method == "GET" && matches!(path, "/v1/models" | "/models") {
        return ("200 OK", r#"{"data":[]}"#.into());
    }
    if method == "GET" {
        assert_eq!(path, "/v8/management/config.yaml");
        return ("200 OK", if v8 { v8_yaml_from_legacy_json(persisted) } else { serde_norway::to_string(persisted).unwrap() });
    }
    let mut status = "200 OK";
    let mut response = "{\"status\":\"ok\"}".to_string();
    if path == "/v8/management/config/oauth/model-alias" {
        *oauth_writes += 1;
        if failure == Failure::Rollback && *oauth_writes == 2 {
            status = "500 Internal Server Error";
        } else {
            persisted["oauth-model-alias"] = serde_json::from_slice(body).unwrap();
            if failure == Failure::OauthAfterWrite && *oauth_writes == 1 {
                status = "500 Internal Server Error";
            }
        }
    } else {
        *yaml_writes += 1;
        let fail_before = (*yaml_writes == 1 && matches!(failure, Failure::YamlBeforeWrite | Failure::Rollback | Failure::ForeignChange))
            || (*yaml_writes == 2 && failure == Failure::SecondYamlBeforeWrite);
        if fail_before {
            status = "500 Internal Server Error";
            if failure == Failure::ForeignChange { persisted["debug"] = json!(true); }
        } else {
            let suffix = path.strip_prefix("/v8/management/config/").unwrap_or_else(|| panic!("unexpected management path: {path}"));
            match (method, suffix) {
                ("PUT", "requests/payload") => persisted["payload"] = serde_json::from_slice(body).unwrap(),
                ("DELETE", "requests/payload") => { persisted.as_object_mut().unwrap().remove("payload"); }
                ("PUT", p) if p.starts_with("api-keys/") => {
                    let provider = p.strip_prefix("api-keys/").unwrap();
                    let groups: serde_norway::Value = serde_json::from_slice(body).unwrap();
                    let seq = groups.as_sequence().unwrap();
                    if provider != "openai-compatibility" {
                        for key in seq.iter().flat_map(|g| g["keys"].as_sequence().unwrap()) {
                            assert!(key.get("name").is_none(), "v8 rejects credential names");
                        }
                    }
                    if provider == "openai-compatibility" && seq.iter().any(|g| g.get("proxy-url").is_some()) {
                        status = "400 Bad Request";
                        response = "{\"error\":\"invalid_config: field proxy-url not found in type config.OpenAICompatibility\"}".into();
                    } else {
                        persisted[legacy_family(provider)] = serde_json::to_value(flatten_v8_provider_groups(provider, &groups).unwrap()).unwrap();
                    }
                }
                ("DELETE", p) if p.starts_with("api-keys/") => {
                    persisted.as_object_mut().unwrap().remove(legacy_family(p.strip_prefix("api-keys/").unwrap()));
                }
                _ => panic!("unexpected management request: {method} {path}"),
            }
            if *yaml_writes == 1 && failure == Failure::YamlAfterWrite { status = "500 Internal Server Error"; }
        }
    }
    if status.starts_with("500") { response = "{\"error\":\"write_failed\"}".into(); }
    (status, response)
}

struct MockCore {
    config: GuiConfigFile,
    finished: Arc<AtomicBool>,
    server: Option<std::thread::JoinHandle<(Value, Vec<String>)>>,
}

impl MockCore {
    fn new(initial: &str, failure: Failure) -> Self { Self::with_response_layout(initial, failure, false) }
    fn new_v8(initial: &str, failure: Failure) -> Self { Self::with_response_layout(initial, failure, true) }

    fn with_response_layout(initial: &str, failure: Failure, v8: bool) -> Self {
        assert!(!current_core_tls_settings().unwrap().enabled);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let server_finished = finished.clone();
        let mut persisted = yaml_json(initial);
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let (mut reqs, mut ow, mut yw) = (Vec::new(), 0, 0);
            while !server_finished.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
                let (mut stream, _) = match listener.accept() {
                    Ok(c) => c,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => { std::thread::sleep(Duration::from_millis(2)); continue; }
                    Err(e) => panic!("mock accept: {e}"),
                };
                let (method, path, body) = read_http_request(&mut stream);
                reqs.push(format!("{method} {path}"));
                let (status, response) = handle_mock_request(&mut persisted, failure, v8, &mut ow, &mut yw, &method, &path, &body);
                write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
            }
            (persisted, reqs)
        });
        Self { config: GuiConfigFile { port, management_secret_key: "test-only".into(), ..Default::default() }, finished, server: Some(server) }
    }

    fn finish(mut self) -> (Value, Vec<String>) {
        self.finished.store(true, Ordering::SeqCst);
        self.server.take().unwrap().join().unwrap()
    }
}

impl Drop for MockCore {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::SeqCst);
        if let Some(s) = self.server.take() { let _ = s.join(); }
    }
}

async fn fetch_yaml(core: &MockCore) -> String { fetch_management_config_yaml(&core.config).await.unwrap() }
async fn put_aliases(core: &MockCore, cur: &str, upd: &str) -> Result<(), String> {
    put_management_alias_config_changes(&core.config, cur, upd).await
}
async fn run_v8_edit(initial: &str, edit: impl FnOnce(&str) -> String) -> (Value, Vec<String>) {
    let core = MockCore::new_v8(initial, Failure::None);
    let cur = fetch_yaml(&core).await;
    put_aliases(&core, &cur, &edit(&cur)).await.unwrap();
    core.finish()
}

fn apply_desktop(home: &Path, port: u16, api_key: &str, model: &str, models: &[AgentModelOption], m: Option<&ClaudeDesktopModelMappings>) -> Result<AgentConfigActionResult, String> {
    apply_agent_configuration_with_oauth(AgentClient::ClaudeDesktop, home, port, api_key, model, AgentConfigurationOptions {
        models, codex_catalog: None, oauth_configuration: false, claude_code_model_mappings: None, claude_desktop_model_mappings: m,
    })
}

fn reset_desktop(home: &Path, port: u16, api_key: &str, model: &str, models: &[AgentModelOption], m: Option<&ClaudeDesktopModelMappings>) -> Result<AgentConfigActionResult, String> {
    reset_agent_configuration_to_default_with_oauth(AgentDefaultConfiguration {
        client: AgentClient::ClaudeDesktop, home, port, api_key, model, models, codex_catalog: None,
        oauth_configuration: false, claude_code_model_mappings: None, claude_desktop_model_mappings: m,
    })
}

fn resolve_desktop_rows(models: &[AgentModelOption], sel: &str, rows: &[(&str, &str, bool)]) -> ClaudeDesktopModelMappings {
    let requested = ClaudeDesktopModelMappings {
        desktop_models: Some(rows.iter().map(|(m, a, c)| desktop_mapping(m, a, *c)).collect()),
        ..ClaudeDesktopModelMappings::all("")
    };
    resolve_claude_desktop_model_mappings(AgentClient::ClaudeDesktop, models, sel, Some(requested)).unwrap().unwrap()
}

fn assert_profile_row(profile: &Value, idx: usize, name: &str, label: &str, ctx1m: bool) {
    let row = &profile["inferenceModels"][idx];
    assert_eq!((&row["name"], &row["labelOverride"], row["supports1m"].as_bool().unwrap_or(false), row["prefer1m"].as_bool().unwrap_or(false)), (&json!(name), &json!(label), ctx1m, ctx1m));
}

async fn save_desktop_acp_alias(config: &GuiConfigFile, home: &Path, context_1m: bool) -> Result<(), String> {
    let model = "acp/gemini-3.8-flash-high";
    let models = test_agent_models(&[model]);
    let mappings = resolve_desktop_rows(&models, model, &[(model, "claude-sonnet-5-5", context_1m)]);
    commit_agent_with_core(config, Some(mappings.clone()), &models, |m| apply_desktop(home, config.port, "test-client", model, &models, m)).await?;
    let paths = config_paths("claude-desktop", home).unwrap();
    assert_eq!(matching_desktop_mappings(&paths, &config_images(&paths).unwrap()), Some(mappings));
    assert_profile_row(&read_json(&paths[2]), 0, "claude-sonnet-5-5", model, context_1m);
    Ok(())
}

struct DesktopRestoreFixture { home: TestHome, id: String, core_a: String, core_b: String }

impl DesktopRestoreFixture {
    fn new() -> Self { Self::build(false, false) }
    fn build(custom: bool, direct: bool) -> Self {
        let home = TestHome::new("desktop-restore");
        let models = test_agent_models(&["model-a", "model-b"]);
        let initial = "openai-compatibility:\n  - name: provider\n    models: [{name: model-a}, {name: model-b}]\n";
        let (mut id, mut cores) = (None, Vec::new());
        for name in ["model-a", "model-b"] {
            let mut m = ClaudeDesktopModelMappings::all(name);
            if custom {
                let alias = if direct && name == "model-a" { String::new() } else { format!("claude-sonnet-4-6-{name}") };
                m.desktop_models = Some(vec![desktop_mapping(name, &alias, true)]);
                m.sonnet = m.desktop_models.as_ref().unwrap()[0].source_or_alias().to_string();
            }
            cores.push(ensure_claude_desktop_model_aliases_in_yaml(initial, &m, &models).unwrap());
            apply_desktop(&home, 8317, "test-key", name, &models, Some(&m)).unwrap();
            if name == "model-a" { id = Some(create_backup("claude-desktop", &home).unwrap().id); }
        }
        Self { home, id: id.unwrap(), core_a: cores.remove(0), core_b: cores.remove(0) }
    }
}

async fn restore_backup(config: &GuiConfigFile, home: &Path, id: &str) -> Result<Vec<String>, String> {
    let plan = prepare_restore_plan(config, "claude-desktop", home, id).await?;
    let fields = plan.preview.differences.iter().map(|d| d.field.clone()).collect();
    let rev = plan.preview.revision.clone();
    execute_restore_plan(config, plan, &rev).await?;
    Ok(fields)
}

async fn run_restore_fixture(custom: bool, direct: bool) -> (DesktopRestoreFixture, Vec<String>, Value) {
    let fixture = DesktopRestoreFixture::build(custom, direct);
    let core = MockCore::new(&fixture.core_b, Failure::None);
    let diffs = restore_backup(&core.config, &fixture.home, &fixture.id).await.unwrap();
    let (persisted, _) = core.finish();
    assert_eq!(persisted, yaml_json(&fixture.core_a));
    (fixture, diffs, persisted)
}

fn commit_profile_backup(home: &Path, inference_models: Value, selected: &str, mappings: ClaudeDesktopModelMappings) -> (Vec<PathBuf>, Vec<(PathBuf, Option<Vec<u8>>)>, String) {
    let paths = agent_config_paths(AgentClient::ClaudeDesktop, home);
    let before = config_images(&paths).unwrap();
    let mut after = before.clone();
    let mut profile: Value = serde_json::from_slice(after[2].1.as_ref().unwrap()).unwrap();
    profile["inferenceModels"] = inference_models;
    after[2].1 = Some(serde_json::to_vec(&profile).unwrap());
    commit_config_with_mappings("claude-desktop", &paths, &before, &after, "update", Some(selected.into()), Some(mappings)).unwrap();
    (paths, after, create_backup("claude-desktop", home).unwrap().id)
}

#[test]
fn v8_yaml_projection_and_legacy_fallbacks() {
    let project = |input| yaml_json(&management_v8_yaml_to_legacy_view(input).unwrap());
    let v = project("config-version: 8\naccess: {api-keys: [client-key]}\noauth:\n  model-alias: {codex: [{name: upstream, alias: public, fork: true}]}\nrequests:\n  payload: {override: [{models: [{name: public}], params: {reasoning.effort: high}}]}\napi-keys:\n  codex:\n    - name: codex-group\n      base-url: https://codex.example/v1\n      models: [{name: model-a}]\n      keys:\n        - {api-key: first, priority: 7}\n        - {api-key: second, priority: null}\n  openai-compatibility:\n    - name: openai-group\n      base-url: https://openai.example/v1\n      keys: [{api-key: third}]\n    - name: empty-openai-group\n      base-url: https://empty.example/v1\n      keys: []\n");
    assert_eq!(
        (&v["api-keys"], &v["oauth-model-alias"]["codex"][0]["alias"], &v["payload"]["override"][0]["params"]["reasoning.effort"], &v["gemini-api-key"]),
        (&json!(["client-key"]), &json!("public"), &json!("high"), &json!([]))
    );
    assert!(v["access"].get("api-keys").is_none() && v["oauth"].get("model-alias").is_none() && v["requests"].get("payload").is_none());
    assert_eq!(
        (&v["codex-api-key"][0]["api-key"], &v["codex-api-key"][0]["priority"], &v["codex-api-key"][0]["models"][0]["name"], &v["codex-api-key"][1]["api-key"], &v["openai-compatibility"][0]["api-key-entries"][0]["api-key"]),
        (&json!("first"), &json!(7), &json!("model-a"), &json!("second"), &json!("third"))
    );
    assert!(v["codex-api-key"][1].get("priority").is_none() && v["openai-compatibility"][1].get("api-key-entries").is_none());

    let non_v8 = "# mock legacy config\nport: 8317\n";
    assert_eq!(management_v8_yaml_to_legacy_view(non_v8).unwrap(), non_v8);

    let legacy_only = project("config-version: 8\napi-keys: [client-key]\ncodex-api-key: [{api-key: upstream-key, models: [{name: model-a}]}]\n");
    assert_eq!((&legacy_only["api-keys"], &legacy_only["codex-api-key"][0]["models"][0]["name"]), (&json!(["client-key"]), &json!("model-a")));
    let mixed = project("config-version: 8\napi-keys: {codex: []}\naccess: {api-keys: []}\ncodex-api-key: [{api-key: old-key}]\nclaude-api-key: [{api-key: retained-key}]\n");
    assert_eq!((&mixed["api-keys"], &mixed["codex-api-key"], &mixed["claude-api-key"][0]["api-key"]), (&json!([]), &json!([]), &json!("retained-key")));

    assert_eq!(project("config-version: 8\n"), project("config-version: 8\naccess: {}\noauth: {}\nrequests: {}\n"));
    let sib = project("config-version: 8\noauth: {auth-dir: credentials, model-alias: {}}\nrequests: {proxy-url: direct, payload: {}}\n");
    assert_eq!((&sib["oauth"]["auth-dir"], &sib["requests"]["proxy-url"]), (&json!("credentials"), &json!("direct")));
}

#[test]
fn v8_provider_grouping_preserves_names_fields_and_proxy_overrides() {
    let groups = serde_norway::from_str("- name: codex-1\n  base-url: https://gateway.example/v1\n  models: [{name: deepseek-chat, alias: my-deepseek}]\n  keys:\n    - {name: DeepSeek, api-key: first, weight: 2}\n    - {api-key: second, priority: 0}\n").unwrap();
    let records = flatten_v8_provider_groups("codex", &groups).unwrap();
    let updated = group_legacy_provider_records("codex", &records).unwrap();
    let v = serde_json::to_value(&updated).unwrap();
    assert_eq!((&v[0]["name"], &v[0]["keys"][0]["weight"], &v[1]["name"]), (&json!("DeepSeek"), &json!(2), &json!("codex-2")));
    assert!(v[0]["keys"][0].get("name").is_none() && v[1]["keys"][0].get("name").is_none());
    assert_eq!(flatten_v8_provider_groups("codex", &updated).unwrap(), records);

    for provider in ["codex", "claude", "gemini", "openai-compatibility"] {
        let recs = serde_norway::from_str("- name: provider\n  api-key: test-key\n  test-model: old\n  testModel: old\n  disable-cooling: false\n  request-retry: 0\n  models:\n    - name: model\n      max-context-length: 65536\n      thinking: {zero_allowed: true, zero-allowed: false, dynamic_allowed: true, levels: [low, high]}\n").unwrap();
        let g = group_legacy_provider_records(provider, &recs).unwrap();
        let j = serde_json::to_value(&g).unwrap();
        let t = &j[0]["models"][0]["thinking"];
        assert_eq!((&j[0]["disable-cooling"], &j[0]["request-retry"], &j[0]["models"][0]["max-context-length"], &t["zero-allowed"], &t["dynamic-allowed"]), (&json!(false), &json!(0), &json!(65536), &json!(false), &json!(true)));
        assert!(t.get("zero_allowed").is_none() && t.get("dynamic_allowed").is_none());
        if provider == "openai-compatibility" { assert!(j[0].get("test-model").is_none() && j[0].get("testModel").is_none()); }
        assert_eq!(group_legacy_provider_records(provider, &flatten_v8_provider_groups(provider, &g).unwrap()).unwrap(), g);
    }

    let proxy_recs = serde_norway::from_str("- name: provider\n  proxy-url: direct\n  api-key-entries:\n    - {api-key: inherited-key}\n    - {api-key: overridden-key, proxy-url: 'http://127.0.0.1:8080'}\n").unwrap();
    let pg = group_legacy_provider_records("openai-compatibility", &proxy_recs).unwrap();
    let pj = serde_json::to_value(&pg).unwrap();
    assert!(pj[0].get("proxy-url").is_none());
    assert_eq!((&pj[0]["keys"][0]["proxy-url"], &pj[0]["keys"][1]["proxy-url"]), (&json!("direct"), &json!("http://127.0.0.1:8080")));
    assert_eq!(group_legacy_provider_records("openai-compatibility", &flatten_v8_provider_groups("openai-compatibility", &pg).unwrap()).unwrap(), pg);
}

#[tokio::test(flavor = "current_thread")]
async fn alias_save_v8_targeted_writes_and_provider_round_trips() {
    let (p, _) = run_v8_edit("config-version: 8\n", |cur| format!("{cur}{CURRENT}")).await;
    assert_eq!((&p["oauth-model-alias"], &p["payload"]), (&yaml_json(CURRENT)["oauth-model-alias"], &yaml_json(CURRENT)["payload"]));

    let (p, reqs) = run_v8_edit(CURRENT, |cur| cur.replace("my-alias", "renamed")).await;
    assert_eq!(p, yaml_json(&CURRENT.replace("my-alias", "renamed")));
    assert!(reqs.iter().any(|r| r == "PUT /v8/management/config/oauth/model-alias"));
    assert!(reqs.iter().any(|r| r == "PUT /v8/management/config/requests/payload"));
    assert!(!reqs.iter().any(|r| r == "PUT /v8/management/config.yaml"));

    let prov_initial = format!("{CURRENT}codex-api-key:\n  - api-key: preserved-secret\n    base-url: https://codex.example/v1\n    models: [{{name: model-a}}]\n");
    let (p, reqs) = run_v8_edit(&prov_initial, |cur| cur.replace("name: model-a\n", "name: model-b\n")).await;
    let mut expected = yaml_json(&prov_initial);
    expected["codex-api-key"][0]["models"][0]["name"] = json!("model-b");
    assert_eq!((&p, &p["codex-api-key"][0]["api-key"]), (&expected, &json!("preserved-secret")));
    assert!(reqs.iter().any(|r| r == "PUT /v8/management/config/api-keys/codex"));

    let ds_initial = "codex-api-key:\n  - name: DeepSeek\n    api-key: preserved-secret\n    base-url: https://gateway.example/v1\n    models: [{name: deepseek-chat, alias: original}]\n";
    let (p, _) = run_v8_edit(ds_initial, |cur| cur.replace("alias: original", "alias: renamed")).await;
    let mut expected = yaml_json(ds_initial);
    expected["codex-api-key"][0]["models"][0]["alias"] = json!("renamed");
    assert_eq!(p, expected);
}

#[tokio::test(flavor = "current_thread")]
async fn alias_save_rejects_loss_of_api_access_before_any_write() {
    let initial = format!("{CURRENT}codex-api-key:\n  - api-key: test-key\n    base-url: https://example.test\n    models: [{{name: model-a}}]\nopenai-compatibility:\n  - name: preserved\n    disabled: true\n    api-key-entries: [{{api-key: other-test-key}}]\n    models: [{{name: model-b}}]\n");
    for section in ["codex-api-key", "openai-compatibility"] {
        for mode in ["missing", "empty", "credential"] {
            let mut corrupted = yaml_json(&initial);
            match mode {
                "missing" => { corrupted.as_object_mut().unwrap().remove(section); }
                "empty" => corrupted[section] = json!([]),
                _ => corrupted[section][0].as_object_mut().unwrap().retain(|k, _| !k.starts_with("api-key")),
            }
            let core = MockCore::new(&initial, Failure::None);
            let res = put_aliases(&core, &initial, &serde_norway::to_string(&corrupted).unwrap()).await;
            let (persisted, reqs) = core.finish();
            assert!(res.is_err(), "accepted provider loss: {section}/{mode}");
            assert_eq!(persisted, yaml_json(&initial));
            assert!(!reqs.iter().any(|r| r.starts_with("PUT")));
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn alias_save_failure_recovery_rollback_and_external_changes() {
    let init_parent = "oauth-model-alias: {codex: [{name: gpt-test, alias: my-alias, fork: true}]}\n";
    let core = MockCore::new_v8(init_parent, Failure::YamlAfterWrite);
    let cur = fetch_yaml(&core).await;
    let err = put_aliases(&core, &cur, &format!("{}payload: {{override: []}}\n", cur.replace("my-alias", "renamed"))).await.unwrap_err();
    assert!(err.contains("Original configuration was restored"), "{err}");
    assert_eq!(core.finish().0, yaml_json(init_parent));

    let renamed = CURRENT.replace("my-alias", "renamed");
    for failure in [Failure::YamlBeforeWrite, Failure::YamlAfterWrite, Failure::OauthAfterWrite] {
        let core = MockCore::new(CURRENT, failure);
        assert!(put_aliases(&core, CURRENT, &renamed).await.unwrap_err().contains("Original configuration was restored"));
        let (persisted, reqs) = core.finish();
        assert_eq!(persisted, yaml_json(CURRENT), "{reqs:?}");
        assert_eq!(reqs.iter().filter(|r| r.ends_with("oauth/model-alias")).count(), 2);
    }

    let multi = format!("{CURRENT}codex-api-key:\n  - api-key: preserved-secret\n    models: [{{name: my-alias}}]\n");
    let core = MockCore::new_v8(&multi, Failure::SecondYamlBeforeWrite);
    let cur = fetch_yaml(&core).await;
    assert!(put_aliases(&core, &cur, &cur.replace("my-alias", "renamed")).await.unwrap_err().contains("Original configuration was restored"));
    let (persisted, reqs) = core.finish();
    assert_eq!(persisted, yaml_json(&multi));
    assert!(reqs.iter().any(|r| r == "PUT /v8/management/config/requests/payload") && reqs.iter().any(|r| r == "PUT /v8/management/config/api-keys/codex"));

    let core = MockCore::new(CURRENT, Failure::Rollback);
    let err = put_aliases(&core, CURRENT, &renamed).await.unwrap_err();
    assert!(err.contains("automatic restoration failed") && err.contains("configuration may be partially written"));
    let (persisted, _) = core.finish();
    assert_eq!((&persisted["oauth-model-alias"]["codex"][0]["alias"], &persisted["payload"]), (&json!("renamed"), &yaml_json(CURRENT)["payload"]));

    let core = MockCore::new(CURRENT, Failure::ForeignChange);
    assert!(put_aliases(&core, CURRENT, &renamed).await.unwrap_err().contains("Other configuration changes were detected"));
    let (persisted, reqs) = core.finish();
    assert_eq!((&persisted["debug"], reqs.iter().filter(|r| r.starts_with("PUT")).count()), (&json!(true), 2));

    let core = MockCore::new(CURRENT, Failure::YamlBeforeWrite);
    assert!(put_aliases(&core, CURRENT, &renamed).await.unwrap_err().contains("Original configuration was restored"));
    let restored = fetch_yaml(&core).await;
    let source = resolve_model_alias_edit_source(&restored, "my-alias", &[]).unwrap();
    let edited = edit_model_alias_in_yaml(&restored, "my-alias", &source, "renamed", "high", false).unwrap();
    put_aliases(&core, &restored, &edited).await.unwrap();
    assert_eq!(core.finish().0, yaml_json(&edited));
}

#[tokio::test(flavor = "current_thread")]
async fn alias_save_mixed_edits_concurrency_and_transactions() {
    let with_debug = format!("{CURRENT}debug: true\n");
    let core = MockCore::new(&with_debug, Failure::None);
    put_aliases(&core, CURRENT, &CURRENT.replace("my-alias", "renamed")).await.unwrap();
    assert!(core.finish().1.iter().any(|r| r.starts_with("PUT")));

    for updated in [CURRENT.replace("my-alias", "renamed"), CURRENT.replacen("my-alias", "renamed", 1), CURRENT.replace("high", "low")] {
        let core = MockCore::new(CURRENT, Failure::None);
        put_aliases(&core, CURRENT, &updated).await.unwrap();
        assert_eq!(core.finish().0, yaml_json(&updated));
    }

    let core = MockCore::new(CURRENT, Failure::None);
    let (first, second) = (CURRENT.replace("my-alias", "first"), CURRENT.replace("my-alias", "second"));
    let (a, b) = tokio::join!(put_aliases(&core, CURRENT, &first), put_aliases(&core, CURRENT, &second));
    assert!(a.is_ok() && b.is_ok());
    let (persisted, reqs) = core.finish();
    assert!(persisted == yaml_json(&first) || persisted == yaml_json(&second));
    assert_eq!(reqs.iter().filter(|r| r.starts_with("PUT")).count(), 4);

    let core = MockCore::new(CURRENT, Failure::None);
    let err = commit_management_alias_config_changes(&core.config, CURRENT, &CURRENT.replace("my-alias", "renamed"), || Err::<(), _>("local history write failed".into())).await.unwrap_err();
    assert!(err.contains("local history write failed"));
    assert_eq!(core.finish().0, yaml_json(CURRENT));

    let core = MockCore::new(&with_debug, Failure::None);
    let committed = AtomicBool::new(false);
    commit_management_alias_config_changes(&core.config, CURRENT, CURRENT, || { committed.store(true, Ordering::SeqCst); Ok(()) }).await.unwrap();
    assert!(committed.load(Ordering::SeqCst));
    assert_eq!(core.finish().0, yaml_json(&with_debug));
}

#[tokio::test(flavor = "current_thread")]
async fn desktop_acp_alias_save_and_failure_handling() {
    for (v8, context_1m) in [(false, false), (false, true), (true, false), (true, true)] {
        let home = TestHome::new("desktop-acp-alias");
        let core = MockCore::with_response_layout(ACP_CURRENT, Failure::None, v8);
        save_desktop_acp_alias(&core.config, &home, context_1m).await.unwrap();
        save_desktop_acp_alias(&core.config, &home, context_1m).await.unwrap();
        let (persisted, _) = core.finish();
        let oai = &persisted["openai-compatibility"][0];
        assert!(oai.get("proxy-url").is_none() && oai["api-key-entries"][0]["proxy-url"] == "direct");
        let models = oai["models"].as_array().unwrap();
        assert_eq!((models.len(), &models[0], models[0].get("alias").is_none(), &models[1]["name"], &models[1]["alias"]), (2, &json!({"name": "acp/gemini-3.8-flash-high"}), true, &json!("acp/gemini-3.8-flash-high"), &json!("claude-sonnet-5-5")));
    }

    for failure in [Failure::YamlBeforeWrite, Failure::YamlAfterWrite] {
        let home = TestHome::new("desktop-acp-alias-failure");
        let core = MockCore::new_v8(ACP_CURRENT, failure);
        let before = fetch_yaml(&core).await;
        let err = save_desktop_acp_alias(&core.config, &home, true).await.unwrap_err();
        assert!(err.starts_with("Kernel alias or agent configuration write failed. Original configuration was restored"), "{err}");
        assert!(err.contains("Management API error (500): write_failed"), "{err}");
        assert_eq!(yaml_json(&before), yaml_json(&fetch_yaml(&core).await));
        core.finish();
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires an isolated CPA_DESKTOP_E2E_CONFIG; never use a production config"]
async fn desktop_acp_alias_save_with_isolated_kernel() {
    let path = PathBuf::from(std::env::var_os("CPA_DESKTOP_E2E_CONFIG").expect("set isolated config path"));
    let native = yaml_json(&read_text(&path));
    let port = native["server"]["port"].as_u64().unwrap() as u16;
    assert_ne!(port, 8317);
    assert_eq!(native["server"]["host"], "127.0.0.1");
    assert_eq!(Path::new(native["oauth"]["auth-dir"].as_str().unwrap()), path.parent().unwrap().join("auth"));
    let config = GuiConfigFile { port, management_secret_key: "isolated-test-secret".into(), ..Default::default() };
    save_desktop_acp_alias(&config, path.parent().unwrap(), true).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn desktop_save_discovery_row_context_and_additional_channels() {
    let core = MockCore::new("codex-api-key:\n  - api-key: test-upstream\n    models: [{name: model-a}]\n", Failure::None);
    assert!(fetch_agent_models(core.config.port, "test-client").await.unwrap().is_empty());
    let models = test_agent_models(&["model-a"]);
    let profile = parse_json(&commit_agent_with_core(&core.config, Some(ClaudeDesktopModelMappings::all("model-a")), &models, |m| {
        build_claude_desktop_profile(None, "http://127.0.0.1:8317", "test-client", "model-a", &models, m)
    }).await.unwrap());
    assert!(!profile["inferenceModels"].as_array().unwrap().is_empty() && fetch_agent_models(core.config.port, "test-client").await.unwrap().is_empty());
    let (persisted, reqs) = core.finish();
    assert!(persisted["codex-api-key"][0]["models"].as_array().unwrap().iter().any(|m| m["alias"] == CLAUDE_DESKTOP_SONNET_MODEL_ID));
    assert_eq!(reqs.iter().filter(|r| *r == "GET /v1/models").count(), 2);
    assert!(!reqs.iter().any(|r| r.contains("/v1/messages")));

    let home = TestHome::new("desktop-row-context");
    let paths = config_paths("claude-desktop", &home).unwrap();
    let row_models = test_agent_models(&["model-a", "model-b", "model-c"]);
    let mappings = resolve_desktop_rows(&row_models, "model-a", &[("model-a", "claude-opus-5", true), ("model-b", "claude-sonnet-5", false), ("model-c", "claude-haiku-4-5", false)]);
    let mut previous = mappings.clone();
    previous.desktop_models.as_mut().unwrap()[0].context_1m = false;
    apply_desktop(&home, 8317, "client-key", "model-a", &row_models, Some(&previous)).unwrap();
    let core = MockCore::new("codex-api-key:\n  - models: [{name: model-a}, {name: model-b}, {name: model-c}]\n", Failure::None);
    commit_agent_with_core(&core.config, Some(mappings.clone()), &row_models, |m| apply_desktop(&home, 8317, "client-key", "model-a", &row_models, m)).await.unwrap();
    let (persisted, _) = core.finish();
    let reloaded = matching_desktop_mappings(&paths, &config_images(&paths).unwrap()).unwrap();
    assert_eq!(reloaded, mappings);
    let entries = reloaded.desktop_models.as_ref().unwrap();
    assert_eq!(entries.iter().map(|e| e.context_1m).collect::<Vec<_>>(), [true, false, false]);
    let profile = read_json(&paths[2]);
    for (idx, entry) in entries.iter().enumerate() {
        assert_profile_row(&profile, idx, &entry.alias, &entry.model, idx == 0);
        assert!(persisted["codex-api-key"][0]["models"].as_array().unwrap().iter().any(|m| m["name"] == entry.model && m["alias"] == entry.alias));
    }
    let check_ctx = || {
        let r = serde_json::to_value(current_desktop_mappings(&home).unwrap()).unwrap();
        assert_eq!([&r["desktopModels"][0]["context1m"], &r["desktopModels"][1]["context1m"], &r["desktopModels"][2]["context1m"]], [&json!(true), &json!(false), &json!(false)]);
    };
    check_ctx();
    let mut enriched = profile.clone();
    enriched["inferenceModels"][0]["contextWindow"] = json!(1_000_000);
    enriched["inferenceModels"][1]["custom"] = json!({"keep": true});
    write_file(&paths[2], enriched.to_string());
    assert_eq!(matching_desktop_mappings(&paths, &config_images(&paths).unwrap()), Some(mappings.clone()));
    for (field, val) in [("name", json!("claude-opus-4-6")), ("labelOverride", json!("another-model")), ("supports1m", json!(false)), ("prefer1m", json!(false))] {
        let mut changed = enriched.clone();
        changed["inferenceModels"][0][field] = val;
        write_file(&paths[2], changed.to_string());
        assert!(matching_desktop_mappings(&paths, &config_images(&paths).unwrap()).is_none(), "{field}");
    }
    write_file(&paths[2], enriched.to_string());
    check_ctx();

    for section in ["xai-api-key", "meta-api-key", "vertex-api-key", "interactions-api-key"] {
        for fail in [false, true] {
            let init = format!("{section}:\n  - api-key: preserved-secret\n    base-url: https://provider.test\n    models: [{{name: model-a}}]\n");
            let core = MockCore::new(&init, Failure::None);
            let res = commit_agent_with_core(&core.config, Some(ClaudeDesktopModelMappings::all("model-a")), &models, |_| if fail { Err("local write rejected".into()) } else { Ok(()) }).await;
            let (persisted, _) = core.finish();
            if fail {
                assert!(res.is_err() && persisted == yaml_json(&init));
            } else {
                res.unwrap();
                assert_eq!((&persisted[section][0]["api-key"], &persisted[section][0]["base-url"]), (&json!("preserved-secret"), &json!("https://provider.test")));
                assert!(persisted[section][0]["models"].as_array().unwrap().iter().any(|e| e["alias"] == CLAUDE_DESKTOP_SONNET_MODEL_ID));
            }
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn desktop_backup_restore_standard_custom_and_direct_models() {
    let (fixture, diffs, _) = run_restore_fixture(false, false).await;
    assert!(!diffs.is_empty() && current_desktop_mappings(&fixture.home).unwrap().opus == "model-a");

    let (fixture, diffs, _) = run_restore_fixture(true, false).await;
    assert!(diffs.iter().any(|f| f == "modelMappings.claude-sonnet-4-6-model-a") && diffs.iter().any(|f| f == "modelMappings.claude-sonnet-4-6-model-b"));
    let entries = current_desktop_mappings(&fixture.home).unwrap().desktop_models.unwrap();
    assert_eq!((entries.len(), entries[0].model.as_str(), entries[0].alias.as_str(), entries[0].context_1m), (1, "model-a", "claude-sonnet-4-6-model-a", true));
    let p = read_json(&agent_config_paths(AgentClient::ClaudeDesktop, &fixture.home)[2]);
    assert_eq!((&p["inferenceModels"][0]["name"], &p["inferenceModels"][0]["labelOverride"]), (&json!(entries[0].alias), &json!("model-a")));

    let (fixture, _, persisted) = run_restore_fixture(true, true).await;
    let m = current_desktop_mappings(&fixture.home).unwrap();
    let entry = &m.desktop_models.as_ref().unwrap()[0];
    assert!(entry.alias.is_empty() && entry.model == "model-a" && m.sonnet == entry.model);
    let p = read_json(&agent_config_paths(AgentClient::ClaudeDesktop, &fixture.home)[2]);
    assert_eq!((&p["inferenceModels"][0]["name"], &p["inferenceModels"][0]["labelOverride"]), (&json!(entry.model), &json!(entry.model)));
    assert!(!persisted.to_string().contains("\"alias\""));
}

#[tokio::test(flavor = "current_thread")]
async fn desktop_backup_restore_legacy_profiles_and_direct_legacy_id() {
    for source in ["claude-sonnet-test", LEGACY_CLAUDE_DESKTOP_MODEL_IDS[1]] {
        let fixture = DesktopRestoreFixture::new();
        let mappings = ClaudeDesktopModelMappings::all(source);
        let (paths, after, backup_id) = commit_profile_backup(&fixture.home, json!(LEGACY_CLAUDE_DESKTOP_MODEL_IDS.map(|name| json!({"name": name}))), source, mappings.clone());
        for routes_exist in [false, true] {
            let mut initial = yaml_json(&format!("{}claude-api-key:\n  - models: [{{name: {source}}}]\n", fixture.core_b));
            if routes_exist {
                for route in LEGACY_CLAUDE_DESKTOP_MODEL_IDS.into_iter().filter(|r| *r != source) {
                    initial["claude-api-key"][0]["models"].as_array_mut().unwrap().push(json!({"name": source, "alias": route, "display-name": managed_claude_alias_display_name(route).unwrap()}));
                }
            }
            let core = MockCore::new(&serde_norway::to_string(&initial).unwrap(), Failure::None);
            restore_backup(&core.config, &fixture.home, &backup_id).await.unwrap();
            assert_eq!((config_images(&paths).unwrap(), current_desktop_mappings(&fixture.home).unwrap()), (after.clone(), mappings.clone()));
            let (persisted, _) = core.finish();
            let models = persisted["claude-api-key"][0]["models"].as_array().unwrap();
            for route in LEGACY_CLAUDE_DESKTOP_MODEL_IDS {
                assert!(models.iter().any(|m| m["name"] == source && m.get("alias").unwrap_or(&m["name"]) == route), "missing {route}: {persisted}");
            }
            assert!(models.iter().any(|m| m["name"] == source && m.get("alias").is_none()));
            assert!(persisted["openai-compatibility"][0]["models"].as_array().unwrap().iter().all(|m| m.get("alias").is_none()));
        }
    }

    let fixture = DesktopRestoreFixture::new();
    let direct = LEGACY_CLAUDE_DESKTOP_MODEL_IDS[0];
    let mappings = ClaudeDesktopModelMappings { opus: "gpt-one".into(), sonnet: direct.into(), haiku: "gpt-two".into(), ..ClaudeDesktopModelMappings::all("") };
    let (paths, after, backup_id) = commit_profile_backup(&fixture.home, json!([{"name": CLAUDE_DESKTOP_OPUS_MODEL_ID, "labelOverride": "gpt-one"}, {"name": direct}, {"name": CLAUDE_DESKTOP_HAIKU_MODEL_ID, "labelOverride": "gpt-two"}]), direct, mappings);
    let core = MockCore::new(&format!("openai-compatibility:\n  - name: provider\n    models: [{{name: gpt-one}}, {{name: gpt-two}}, {{name: {direct}}}]\n"), Failure::None);
    restore_backup(&core.config, &fixture.home, &backup_id).await.unwrap();
    assert_eq!(config_images(&paths).unwrap(), after);
    let (persisted, _) = core.finish();
    let models = persisted["openai-compatibility"][0]["models"].as_array().unwrap();
    assert!(models.iter().any(|m| m["name"] == direct && m.get("alias").is_none()));
    for (alias, source) in [(CLAUDE_DESKTOP_OPUS_MODEL_ID, "gpt-one"), (CLAUDE_DESKTOP_HAIKU_MODEL_ID, "gpt-two")] {
        assert!(models.iter().any(|m| m["name"] == source && m["alias"] == alias));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn desktop_backup_restore_conflict_and_failure_rollbacks() {
    let fixture = DesktopRestoreFixture::new();
    let core = MockCore::new(&fixture.core_b, Failure::None);
    let preview = prepare_restore_plan(&core.config, "claude-desktop", &fixture.home, &fixture.id).await.unwrap();
    let changed = fixture.core_b.replace("model-b", "externally-changed-model");
    put_aliases(&core, &fixture.core_b, &changed).await.unwrap();
    let plan = prepare_restore_plan(&core.config, "claude-desktop", &fixture.home, &fixture.id).await.unwrap();
    assert!(execute_restore_plan(&core.config, plan, &preview.preview.revision).await.unwrap_err().contains("changed after preview"));
    assert_eq!((current_desktop_mappings(&fixture.home).unwrap().opus.as_str(), core.finish().0), ("model-b", yaml_json(&changed)));

    let fixture = DesktopRestoreFixture::new();
    let core = MockCore::new(&fixture.core_b, Failure::None);
    let plan = prepare_restore_plan(&core.config, "claude-desktop", &fixture.home, &fixture.id).await.unwrap();
    let rev = plan.preview.revision.clone();
    let paths = config_paths("claude-desktop", &fixture.home).unwrap();
    write_file(&paths[0], r#"{"deploymentMode":"3p","external":true}"#);
    let before = config_images(&paths).unwrap();
    assert!(execute_restore_plan(&core.config, plan, &rev).await.unwrap_err().contains("Original configuration was restored"));
    assert_eq!((config_images(&paths).unwrap(), current_desktop_mappings(&fixture.home).unwrap().opus.as_str(), core.finish().0), (before, "model-b", yaml_json(&fixture.core_b)));

    let fixture = DesktopRestoreFixture::new();
    let core = MockCore::new(&fixture.core_b, Failure::YamlAfterWrite);
    let paths = config_paths("claude-desktop", &fixture.home).unwrap();
    let before = config_images(&paths).unwrap();
    assert!(restore_backup(&core.config, &fixture.home, &fixture.id).await.is_err());
    assert_eq!((config_images(&paths).unwrap(), current_desktop_mappings(&fixture.home).unwrap().opus.as_str(), core.finish().0), (before, "model-b", yaml_json(&fixture.core_b)));
}

#[tokio::test(flavor = "current_thread")]
async fn desktop_update_and_template_preserve_core_access_and_rollback_failed_local_changes() {
    let initial = "debug: true\napi-keys: [client-key]\nopenai-compatibility:\n  - name: provider\n    base-url: https://provider.test/v1\n    api-key-entries: [{api-key: provider-secret}]\n    custom: {nested: keep}\n    models: [{name: model-a}]\ncodex-api-key:\n  - api-key: unrelated-secret\n    base-url: https://codex.test\n    models: [{name: unrelated-model}]\n";
    let legacy = initial.replace("{name: model-a}", &format!("{{name: model-a, alias: {CLAUDE_DESKTOP_OPUS_MODEL_ID}}}"));
    let models = test_agent_models(&["model-a"]);
    let mappings = ClaudeDesktopModelMappings::all("model-a");
    for initial in [initial, legacy.as_str()] {
        for (template, fail) in [(false, false), (false, true), (true, false), (true, true)] {
            let home = TestHome::new("desktop-protected-update");
            let paths = config_paths("claude-desktop", &home).unwrap();
            if template { write_file(&paths[0], "broken-client-config"); }
            let before = config_images(&paths).unwrap();
            let core = MockCore::new(initial, Failure::None);
            let result = commit_agent_with_core(&core.config, Some(mappings.clone()), &models, |m| {
                if fail { return Err("local write rejected".into()); }
                if template { reset_desktop(&home, 8317, "client-key", "model-a", &models, m) } else { apply_desktop(&home, 8317, "client-key", "model-a", &models, m) }
            }).await;
            let (persisted, _) = core.finish();
            if fail {
                assert!(result.is_err() && persisted == yaml_json(initial) && before == config_images(&paths).unwrap());
            } else {
                result.unwrap();
                let orig = yaml_json(initial);
                assert_eq!((&persisted["api-keys"], &persisted["codex-api-key"], &persisted["debug"]), (&orig["api-keys"], &orig["codex-api-key"], &json!(true)));
                assert_eq!(without_models(&persisted["openai-compatibility"][0]), without_models(&orig["openai-compatibility"][0]));
                assert_eq!(current_desktop_mappings(&home).unwrap().opus, "model-a");
            }
            assert_eq!(test_backup_count(AgentClient::ClaudeDesktop, &home), 0);
        }
    }
}
