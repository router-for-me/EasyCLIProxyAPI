use super::support::*;
use super::*;
use serde_json::{json, Map, Value};

const CORDIS_PATCH_HEADER: &str = "# Your patch layer for this dsh profile, applied after every bundle layer:\n# a top-level YAML array of loader patch entries (id-targeted config\n# overrides, disables, and insert lists; `!!js` expressions allowed).\n";

fn models() -> Vec<AgentModelOption> {
    parse_agent_model_options(&json!({"data":[
        {"id":"vision","input_modalities":["text","image"],"context_window":128000},
        {"id":"text-only","inputModalities":["text"]},
        {"id":"unknown"}
    ]}))
    .unwrap()
}

fn harness_paths(home: &Path) -> Vec<PathBuf> { agent_config_paths(AgentClient::DeepSeekHarness, home) }
fn root(home: &Path) -> Value { yaml_json(&read_text(&harness_paths(home)[0])) }
fn provider(home: &Path) -> Value { root(home)["llm-pi-ai"]["providers"][DEEPSEEK_HARNESS_PROVIDER_ID].clone() }
fn apply(home: &Path, m: &[AgentModelOption]) -> AgentConfigActionResult {
    apply_agent_configuration(AgentClient::DeepSeekHarness, home, 8317, "test-key", "vision", m, None).unwrap()
}
fn snap(home: &Path, m: &[AgentModelOption]) -> HarnessEditorSnapshot { harness_editor_snapshot(home, m, 8317).unwrap() }
fn request(s: HarnessEditorSnapshot) -> HarnessEditorRequest { HarnessEditorRequest { revision: s.revision, models: s.models, provider: s.provider } }
fn edit_req(home: &Path, m: &[AgentModelOption]) -> HarnessEditorRequest { request(snap(home, m)) }
fn save_ok(home: &Path, m: &[AgentModelOption], req: HarnessEditorRequest) { save_harness_editor(home, m, 8317, req).unwrap(); }
fn save_err(home: &Path, m: &[AgentModelOption], req: HarnessEditorRequest) -> String { save_harness_editor(home, m, 8317, req).err().unwrap() }
fn obj(v: Value) -> Map<String, Value> { v.as_object().unwrap().clone() }
fn compat_meta(compat: Value) -> Option<Value> { harness_api_metadata(&json!({"compat": compat})) }
fn cordis_seq(raw: &str) -> Vec<Value> { yaml_json(raw).as_array().unwrap().clone() }
fn cordis_find(raw: &str, id: &str) -> Value { cordis_entry(&cordis_seq(raw), id).clone() }

fn edit_root(home: &Path, mutate: impl FnOnce(&mut Value)) {
    let path = &harness_paths(home)[0];
    let mut doc = yaml_json(&read_text(path));
    mutate(&mut doc);
    write_file(path, serde_norway::to_string(&doc).unwrap());
}

fn edit_model0(home: &Path, mutate: impl FnOnce(&mut Value)) {
    edit_root(home, |doc| mutate(&mut doc["llm-pi-ai"]["providers"][DEEPSEEK_HARNESS_PROVIDER_ID]["models"][0]));
}

fn edit_save(home: &Path, m: &[AgentModelOption], mutate: impl FnOnce(&mut HarnessEditorRequest)) {
    let mut req = edit_req(home, m);
    mutate(&mut req);
    save_ok(home, m, req);
}

fn cordis_patch_home(name: &str) -> (TestHome, PathBuf) {
    let home = TestHome::new(name);
    let patch_file = home.write(".dsh/profiles/desktop/cordis.patch.yml", format!("{CORDIS_PATCH_HEADER}- id: ui-chat\n  config:\n    transcriptView: standard\n"));
    (home, patch_file)
}

fn reset_harness_template(home: &Path) {
    let m = models();
    reset_agent_configuration_to_default_with_oauth(AgentDefaultConfiguration {
        client: AgentClient::DeepSeekHarness, home, port: 8317, api_key: "test-key", model: "vision",
        models: &m, codex_catalog: None, oauth_configuration: false,
        claude_code_model_mappings: None, claude_desktop_model_mappings: None,
    }).unwrap();
}

fn cordis_entry<'a>(seq: &'a [Value], id: &str) -> &'a Value {
    seq.iter().find(|item| item.get("id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("missing Cordis patch entry {id}"))
}

#[test]
fn harness_api_defaults_support_aliases_and_model_maps_without_guessing() {
    let models = parse_agent_model_options(&json!({"data":[
        {"id":"original","alias":"alias","fork":true,"supported_input_modalities":[" TEXT ","IMAGE","image"],"max_output_tokens":8192,"reasoning_efforts":{"off":null,"high":"high"}},
        {"id":"camel-modalities","supportedInputModalities":["text","image","audio"],"max_completion_tokens":65536},
        {"id":"camel-tokens","maxCompletionTokens":32768},
        {"id":"empty","input_modalities":[]}, {"id":"gpt-known-name"}
    ]})).unwrap();
    assert_eq!(models[0].input_modalities, Some(strs(&["text", "image"])));
    assert_eq!(models[0].harness_metadata, models[1].harness_metadata);
    assert_eq!(models[1].name, "alias");
    assert_eq!(models[2].input_modalities, Some(strs(&["text", "image"])));
    for (idx, max_tokens) in [(1, 8192), (2, 65536), (3, 32768)] {
        assert_eq!(models[idx].harness_metadata.as_ref().unwrap()["maxTokens"], max_tokens);
    }
    assert!(models[3..].iter().all(|m| m.input_modalities.is_none()));
    let mapped = parse_agent_model_options(&json!({"models":{"vision":{"input":["image"]},"unknown":{}}})).unwrap();
    assert_eq!(mapped.iter().find(|m| m.name == "vision").unwrap().input_modalities, Some(strs(&["image"])));
}

#[tokio::test]
async fn harness_discovery_uses_authenticated_models_endpoint() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (mut req, mut buf) = (Vec::new(), [0; 2048]);
        while !req.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = socket.read(&mut buf).unwrap();
            assert!(n > 0);
            req.extend_from_slice(&buf[..n]);
        }
        let req = String::from_utf8(req).unwrap().to_ascii_lowercase();
        assert!(req.starts_with("get /v1/models http/1.1\r\n"));
        assert!(req.contains("authorization: bearer test-harness-key\r\n") && !req.contains("client_version"));
        let body = r#"{"data":[{"id":"vision","input_modalities":["text","image"]},{"id":"unknown"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let models = fetch_agent_models(port, "test-harness-key").await.unwrap();
    server.join().unwrap();
    assert_eq!(models.len(), 2);
    assert!(models[1].input_modalities.is_none());
}

#[test]
fn harness_context_enrichment_and_vision_upgrade() {
    let home = TestHome::new("harness-context-enrichment");
    let mut m = models();
    let runtime = codex_catalog::parse_runtime_models(&json!({"models":[
        {"slug":"VISION","context_window":272000,"max_context_window":872000,"input_modalities":["text"]},
        {"slug":"text-only","max_context_window":131072,"input_modalities":["text","image"]},
        {"slug":"unknown","input_modalities":["text","image"]}
    ]})).unwrap();
    enrich_harness_context_windows(&mut m, &runtime, None).unwrap();
    assert_eq!((m[0].context_window, m[1].context_window, m[2].context_window), (Some(272000), Some(131072), None));
    assert_eq!((&m[1].input_modalities, &m[2].input_modalities), (&Some(strs(&["text"])), &None));

    enrich_harness_context_windows(&mut m, &[], Some("codex-api-key:\n  - models:\n      - name: upstream-model\n        alias: vision\n        max-context-length: 64000\n")).unwrap();
    let s = snap(&home, &m);
    assert_eq!(s.models[0].defaults["contextWindow"], 64000);
    assert!(s.models.iter().all(|x| x.configuration.is_empty()));
    apply(&home, &m);
    assert_eq!(provider(&home)["models"][0]["contextWindow"], 64000);

    edit_save(&home, &m, |e| { e.models[0].configuration.insert("contextWindow".into(), json!(96000)); });
    enrich_harness_context_windows(&mut m, &runtime, None).unwrap();
    apply(&home, &m);
    assert_eq!(provider(&home)["models"][0]["contextWindow"], 96000);
    edit_save(&home, &m, |e| e.models[0].configuration.clear());
    assert_eq!(provider(&home)["models"][0]["contextWindow"], 272000);

    let old = json!({"llm-pi-ai":{"providers":{DEEPSEEK_HARNESS_PROVIDER_ID:{"models":[{"id":"text-only","input":["text"]},{"id":"unknown"}]}}}});
    let mut state: DeepSeekHarnessCatalogState = serde_json::from_value(json!({"generated_models":{"text-only":{"input":["text"]},"unknown":{}}})).unwrap();
    let subset = &models()[1..];
    let rendered = build_deepseek_harness_catalog_settings(
        Some(&serde_norway::to_string(&old).unwrap()), "http://127.0.0.1:8317/v1", "text-only", subset, &mut state,
    ).unwrap();
    for item in yaml_json(&rendered)["llm-pi-ai"]["providers"][DEEPSEEK_HARNESS_PROVIDER_ID]["models"].as_array().unwrap() {
        assert_eq!(item["input"], json!(["text", "image"]));
    }
    assert_eq!(build_deepseek_harness_catalog_settings(Some(&rendered), "http://127.0.0.1:8317/v1", "text-only", subset, &mut state).unwrap(), rendered);
}

#[test]
fn harness_refreshes_api_defaults_preserves_overrides_and_applies_protocol_drafts() {
    let home = TestHome::new("harness-catalog-refresh");
    let mut m = models();
    apply(&home, &m);
    assert!(provider(&home)["models"].as_array().unwrap().iter().all(|x| x["input"] == json!(["text", "image"])));
    assert_eq!(apply(&home, &m).outcome, "unchanged");

    let initial = snap(&home, &m);
    assert!(initial.models.iter().all(|x| x.configuration.is_empty() && x.defaults["input"] == json!(["text", "image"])));
    let mut edit = request(initial);
    edit.models[1].configuration = obj(json!({"name":"Text model","maxTokens":4096,"reasoningEfforts":false,"compat":{"supportsDeveloperRole":false}}));
    edit.models[2].configuration = obj(json!({"input":["text","image"]}));
    edit.provider = obj(json!({"defaultInput":["text","image"],"timeoutMs":60000,"retryPolicy":{"mode":"normal","maxRetries":3}}));
    save_ok(&home, &m, edit);

    m[0].input_modalities = Some(strs(&["text"]));
    m[0].context_window = Some(256000);
    apply(&home, &m);
    let p = provider(&home);
    assert_eq!(
        (&p["models"][0]["input"], &p["models"][0]["contextWindow"], &p["models"][1]["name"], &p["models"][1]["maxTokens"], &p["models"][2]["input"], &p["defaultInput"], &root(&home)["agent-default-model"]["model"]),
        (&json!(["text", "image"]), &json!(256000), &json!("Text model"), &json!(4096), &json!(["text", "image"]), &json!(["text", "image"]), &json!("vision"))
    );

    edit_save(&home, &m, |r| { r.models.iter_mut().for_each(|x| x.configuration.clear()); r.provider.clear(); });
    apply(&home, &m);
    let updated = provider(&home);
    assert!(updated["models"][1].get("maxTokens").is_none() && updated["models"][1].get("compat").is_none() && updated.get("defaultInput").is_none());
    assert_eq!(updated["models"][2]["input"], json!(["text", "image"]));

    let draft_home = TestHome::new("harness-catalog-draft");
    let mut dm = models();
    dm[2].harness_metadata = compat_meta(json!({"supportsStore":false,"supportsMaxOutputTokens":false,"supportsTemperature":false}));
    edit_save(&draft_home, &dm, |e| {
        e.provider = obj(json!({"api":"openai-responses","compat":{"supportsMaxOutputTokens":false},"transport":"sse"}));
        e.models[2].configuration.insert("input".into(), json!(["text", "image"]));
    });
    let paths = harness_paths(&draft_home);
    assert!(!paths[0].exists() && !paths[1].exists());
    apply(&draft_home, &dm);
    let dp = provider(&draft_home);
    assert_eq!((&dp["api"], &dp["models"][2]["compat"], &dp["models"][2]["input"]), (&json!("openai-responses"), &json!({"supportsMaxOutputTokens":false}), &json!(["text", "image"])));
    assert!(inspect_deepseek_harness_config(&paths, 8317, "test-key").unwrap().0);

    edit_save(&draft_home, &dm, |e| e.provider = obj(json!({"api":"anthropic-messages","compat":{"supportsTemperature":false}})));
    assert_eq!((&provider(&draft_home)["baseURL"], &provider(&draft_home)["models"][2]["compat"]), (&json!("http://127.0.0.1:8317"), &json!({"supportsTemperature":false})));
    assert!(inspect_deepseek_harness_config(&paths, 8317, "test-key").unwrap().0);
    apply(&draft_home, &dm);
    assert_eq!(provider(&draft_home)["baseURL"], "http://127.0.0.1:8317");
}

#[test]
fn harness_empty_catalog_and_validation_guards() {
    let home = TestHome::new("harness-empty-catalog");
    let m = models();
    apply(&home, &m);
    let mut paths = harness_paths(&home);
    paths.push(deepseek_harness_catalog_state_path(&paths).unwrap());
    for selection in [root(&home).get("agent-default-model").cloned(), Some(json!({"provider":"deepseek","model":"deepseek-chat"})), None] {
        edit_root(&home, |doc| match selection {
            Some(sel) => doc["agent-default-model"] = sel,
            None => { doc.as_object_mut().unwrap().remove("agent-default-model"); }
        });
        let before = config_images(&paths).unwrap();
        let mut edit = edit_req(&home, &[]);
        edit.provider.insert("timeoutMs".into(), json!(60000));
        assert!(save_harness_editor(&home, &[], 8317, edit).is_err());
        assert_eq!(config_images(&paths).unwrap(), before);
        assert_eq!(provider(&home)["models"].as_array().unwrap().len(), 3);
    }

    let draft_home = TestHome::new("harness-empty-catalog-draft");
    edit_save(&draft_home, &[], |e| { e.provider.insert("timeoutMs".into(), json!(60000)); });
    assert!(harness_paths(&draft_home).iter().all(|p| !p.exists()));
    assert_eq!(snap(&draft_home, &[]).provider["timeoutMs"], 60000);
    apply(&draft_home, &m);
    assert_eq!(provider(&draft_home)["timeoutMs"], 60000);

    let val_home = TestHome::new("harness-catalog-validation");
    apply(&val_home, &m);
    let mut changed = m.clone();
    changed[0].context_window = Some(64);
    assert!(save_err(&val_home, &changed, edit_req(&val_home, &m)).contains("DSH_MODEL_CATALOG_CHANGED"));
    let mut vpaths = harness_paths(&val_home);
    vpaths.push(deepseek_harness_catalog_state_path(&vpaths).unwrap());
    let before = config_images(&vpaths).unwrap();
    let assert_invalid = |mutate: &dyn Fn(&mut HarnessEditorRequest)| {
        let mut edit = edit_req(&val_home, &m);
        mutate(&mut edit);
        assert!(save_harness_editor(&val_home, &m, 8317, edit).is_err());
        assert_eq!(config_images(&vpaths).unwrap(), before);
    };
    for cfg in [
        json!({"contextWindow":0}), json!({"maxTokens":1.5}), json!({"input":["audio"]}),
        json!({"reasoningEfforts":{"high":null}}), json!({"reasoningEfforts":{"off":null}}),
        json!({"reasoningEfforts":{"off":"none"}}), json!({"reasoningEfforts":{}}),
        json!({"compat":{"supportsTemperature":true}}), json!({"compat":{"supportsStore":null}}),
        json!({"compat":{"vllmPriority":0.5}}), json!({"unknownField":true}),
    ] {
        assert_invalid(&|e| e.models[0].configuration = obj(cfg.clone()));
    }
    for cfg in [
        json!({"defaultInput":[]}), json!({"streamIdleTimeoutMs":2147483648_u64}),
        json!({"headers":{"x-test":"bad\r\nheader"}}),
        json!({"retryPolicy":{"mode":"normal","backoff":{"initialDelayMs":20000}}}),
        json!({"apiKeyEnv":"UNMANAGED"}),
    ] {
        assert_invalid(&|e| e.provider = obj(cfg.clone()));
    }
}

#[test]
fn harness_imports_external_and_compat_edits_without_freezing_defaults() {
    let home = TestHome::new("harness-catalog-external");
    let m = models();
    apply(&home, &m);
    let stale = edit_req(&home, &m);
    edit_root(&home, |doc| {
        doc["agent-default-model"]["reasoningEffort"] = json!("high");
        doc["unrelated"] = json!({"enabled":true});
        doc["llm-pi-ai"]["providers"]["another"] = json!({"apiKeyEnv":"OTHER"});
        let m0 = &mut doc["llm-pi-ai"]["providers"][DEEPSEEK_HARNESS_PROVIDER_ID]["models"][0];
        m0["name"] = json!("Manual name");
        m0["input"] = json!(["text"]);
        m0["futureExtension"] = json!({"keep":true});
    });
    assert!(save_harness_editor(&home, &m, 8317, stale).is_err());
    let edit = edit_req(&home, &m);
    assert_eq!(edit.models[0].configuration["name"], "Manual name");
    save_ok(&home, &m, edit);
    apply(&home, &m);
    assert_eq!(
        (&root(&home)["agent-default-model"]["reasoningEffort"], &root(&home)["unrelated"], &provider(&home)["models"][0]["futureExtension"], &provider(&home)["models"][0]["input"]),
        (&json!("high"), &json!({"enabled":true}), &json!({"keep":true}), &json!(["text"]))
    );

    let chome = TestHome::new("harness-compat-import");
    let mut cm = models();
    cm[0].harness_metadata = compat_meta(json!({"supportsStore":true,"supportsDeveloperRole":true,"supportsStrictMode":true}));
    apply(&chome, &cm);
    edit_save(&chome, &cm, |e| { e.models[0].configuration.insert("compat".into(), json!({"supportsStrictMode":false})); });

    edit_model0(&chome, |m0| m0["compat"]["supportsStore"] = json!(false));
    let edit = edit_req(&chome, &cm);
    assert_eq!(edit.models[0].configuration["compat"], json!({"supportsStore":false,"supportsStrictMode":false}));
    save_ok(&chome, &cm, edit);
    cm[0].harness_metadata = compat_meta(json!({"supportsStore":true,"supportsDeveloperRole":false,"supportsStrictMode":true}));
    apply(&chome, &cm);
    assert_eq!(provider(&chome)["models"][0]["compat"], json!({"supportsStore":false,"supportsDeveloperRole":false,"supportsStrictMode":false}));

    edit_model0(&chome, |m0| {
        let c = m0["compat"].as_object_mut().unwrap();
        c.remove("supportsStore");
        c.insert("maxTokensField".into(), json!("max_tokens"));
    });
    let edit = edit_req(&chome, &cm);
    assert_eq!(edit.models[0].configuration["compat"], json!({"supportsStrictMode":false,"maxTokensField":"max_tokens"}));
    save_ok(&chome, &cm, edit);
    assert_eq!(provider(&chome)["models"][0]["compat"]["supportsStore"], true);

    edit_model0(&chome, |m0| { m0.as_object_mut().unwrap().remove("compat"); });
    let edit = edit_req(&chome, &cm);
    assert!(!edit.models[0].configuration.contains_key("compat"));
    save_ok(&chome, &cm, edit);
    assert_eq!(provider(&chome)["models"][0]["compat"], json!({"supportsStore":true,"supportsDeveloperRole":false,"supportsStrictMode":true}));
}

#[test]
fn harness_cordis_patch_profile_selection_updates_and_native_default() {
    let home = TestHome::new("harness-cordis-patch");
    let initial = "# Initial patch\n- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    providers:\n      other-provider:\n        displayName: Other\n        models:\n          - id: other-model\n- id: ui-chat\n  name: \"@deepseek-ai/dsh-client-ui-chat\"\n  config:\n    transcriptView: standard\n- id: subagent-model-selection-settings\n  name: \"@deepseek-ai/dsh-tool-subagent/model-selection-settings\"\n  config:\n    enabled: true\n    allowedModels:\n      - provider: other-provider\n        model: other-model\n";
    let patch_file = home.write(".dsh/profiles/desktop/cordis.patch.yml", initial);
    let paths = harness_paths(&home);
    assert_eq!(paths[0], patch_file);
    let m = models();
    apply(&home, &m);

    let updated = read_text(&patch_file);
    let seq = cordis_seq(&updated);
    assert!(seq.len() >= 4);
    let providers = &cordis_entry(&seq, "llm-pi-ai")["config"]["providers"];
    let easy = &providers[DEEPSEEK_HARNESS_PROVIDER_ID];
    assert_eq!(
        (&easy["displayName"], &easy["apiKeyEnv"], &easy["baseURL"], easy["models"].as_array().unwrap().len(), &easy["models"][0]["id"]),
        (&json!("EasyCLIProxyAPI"), &json!(DEEPSEEK_HARNESS_CREDENTIAL), &json!("http://127.0.0.1:8317/v1"), 3, &json!("vision"))
    );
    assert!(providers.get("other-provider").is_some());
    let def = &cordis_entry(&seq, "agent-default-model")["config"];
    assert_eq!((&def["provider"], &def["model"]), (&json!(DEEPSEEK_HARNESS_PROVIDER_ID), &json!("vision")));
    let sub = &cordis_entry(&seq, "subagent-model-selection-settings")["config"];
    assert_eq!(sub["enabled"], true);
    let allowed = sub["allowedModels"].as_array().unwrap();
    for (p, id) in [
        ("other-provider", "other-model"), (DEEPSEEK_HARNESS_PROVIDER_ID, "vision"),
        (DEEPSEEK_HARNESS_PROVIDER_ID, "text-only"), (DEEPSEEK_HARNESS_PROVIDER_ID, "unknown"),
    ] {
        assert!(allowed.iter().any(|x| x["provider"] == p && x["model"] == id));
    }
    assert_eq!(cordis_entry(&seq, "ui-chat")["config"]["transcriptView"], "standard");
    assert_eq!(inspect_deepseek_harness_config(&paths, 8317, "test-key").unwrap(), (true, Some("vision".into())));
    assert!(deepseek_harness_has_managed_marker(&paths).unwrap());

    let s = snap(&home, &m);
    assert_eq!((s.models.len(), s.default_model.as_deref()), (3, Some("vision")));
    let mut edit = request(s);
    edit.models[1].configuration.insert("name".into(), json!("Custom Text Model"));
    save_ok(&home, &m, edit);
    assert_eq!(
        cordis_find(&read_text(&patch_file), "llm-pi-ai")["config"]["providers"][DEEPSEEK_HARNESS_PROVIDER_ID]["models"][1]["name"],
        "Custom Text Model"
    );

    let removal = prepare_deepseek_harness_managed_removal(&paths).unwrap();
    assert_eq!(removal.len(), 2);
    let rem_seq = cordis_seq(&String::from_utf8(removal[0].1.clone().unwrap()).unwrap());
    let rem_prov = &cordis_entry(&rem_seq, "llm-pi-ai")["config"]["providers"];
    assert!(rem_prov.get(DEEPSEEK_HARNESS_PROVIDER_ID).is_none() && rem_prov.get("other-provider").is_some());
    let rem_allowed = cordis_entry(&rem_seq, "subagent-model-selection-settings")["config"]["allowedModels"].as_array().unwrap();
    assert_eq!((rem_allowed.len(), &rem_allowed[0]["provider"]), (1, &json!("other-provider")));

    let restored = build_restored_deepseek_harness_settings(&updated, Some(initial)).unwrap().unwrap();
    let res_prov = &cordis_find(&restored, "llm-pi-ai")["config"]["providers"];
    assert!(res_prov.get(DEEPSEEK_HARNESS_PROVIDER_ID).is_none() && res_prov.get("other-provider").is_some());

    let native_home = TestHome::new("harness-preserve-native-default");
    let native_patch = native_home.write(
        ".dsh/profiles/desktop/cordis.patch.yml",
        "- id: ui-settings-general\n  name: \"@deepseek-ai/dsh-client-ui-settings-general\"\n  config:\n    welcomeNoticeVersion: 2026-08-13.1\n- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    providers:\n      easy-cliproxyapi:\n        apiKeyEnv: EASYCLIPROXYAPI_API_KEY\n        baseURL: http://127.0.0.1:8317/v1\n        api: openai-completions\n        displayName: EasyCLIProxyAPI\n- id: agent-default-model\n  name: \"@deepseek-ai/dsh-agent-default-model\"\n  config:\n    provider: deepseek-account\n    model: deepseek-flash\n    reasoningEffort: high\n",
    );
    apply(&native_home, &m);
    let dm = &cordis_find(&read_text(&native_patch), "agent-default-model")["config"];
    assert_eq!((&dm["provider"], &dm["model"], &dm["reasoningEffort"]), (&json!("deepseek-account"), &json!("deepseek-flash"), &json!("high")));
}

#[test]
fn harness_profile_path_selection_and_settings_fallback() {
    let fallback_home = TestHome::new("harness-fallback-settings");
    let paths = harness_paths(&fallback_home);
    assert_eq!(paths[0], fallback_home.join(".dsh").join(DEEPSEEK_HARNESS_SETTINGS_FILE));
    apply(&fallback_home, &models());
    assert!(paths[0].exists());
    let doc = root(&fallback_home);
    assert!(doc.get("llm-pi-ai").is_some() && doc.get("agent-default-model").is_some());
    assert_eq!(inspect_deepseek_harness_config(&paths, 8317, "test-key").unwrap(), (true, Some("vision".into())));

    let web_home = TestHome::new("harness-web-profile");
    let web_patch = web_home.write(".dsh/profiles/web/cordis.patch.yml", "- id: llm-pi-ai\n");
    assert_eq!(harness_paths(&web_home)[0], web_patch);

    let pref_home = TestHome::new("harness-profile-selection");
    pref_home.write(".dsh/profiles/desktop/cordis.patch.yml", "- id: ui-chat\n");
    let pref_web = pref_home.write(".dsh/profiles/web/cordis.patch.yml", "- id: llm-pi-ai\n  config:\n    providers:\n      cpa-gui: {}\n");
    assert_eq!(harness_paths(&pref_home)[0], pref_web);
}

#[test]
fn harness_template_cordis_settings_idempotency_and_validation() {
    let (home, patch_file) = cordis_patch_home("harness-template-cordis-sequence");
    reset_harness_template(&home);
    let first = read_text(&patch_file);
    assert!(first.starts_with(CORDIS_PATCH_HEADER));
    let header_lines: Vec<_> = first.lines().take(3).collect();
    assert_eq!(header_lines.len(), 3);
    assert!(header_lines.iter().all(|l| l.starts_with('#')) && header_lines[0].contains("Your patch layer for this dsh profile"));
    let parsed = yaml_json(&first);
    assert!(parsed.is_array(), "template output must be a top-level sequence");
    let seq = parsed.as_array().unwrap();
    let prov = &cordis_entry(seq, "llm-pi-ai")["config"]["providers"][DEEPSEEK_HARNESS_PROVIDER_ID];
    assert_eq!((&prov["baseURL"], &prov["apiKeyEnv"]), (&json!("http://127.0.0.1:8317/v1"), &json!(DEEPSEEK_HARNESS_CREDENTIAL)));
    assert_eq!(cordis_entry(seq, "agent-default-model")["config"]["model"], "vision");
    assert!(cordis_entry(seq, "subagent-model-selection-settings")["config"]["enabled"].as_bool().unwrap_or(false));

    reset_harness_template(&home);
    assert_eq!(first, read_text(&patch_file));
    let m = models();
    apply(&home, &m);
    let first_update = read_text(&patch_file);
    assert!(first_update.starts_with(CORDIS_PATCH_HEADER));
    apply(&home, &m);
    let second_update = read_text(&patch_file);
    assert_eq!(first_update, second_update);
    assert!(yaml_json(&second_update).is_array());

    let paths = harness_paths(&home);
    assert_eq!(paths[0], patch_file);
    let before = config_images(&paths).unwrap();
    let updates = vec![
        AgentFileUpdate { path: paths[0].clone(), after: "llm-pi-ai:\n  providers:\n    easy-cliproxyapi:\n      baseURL: http://127.0.0.1:8317/v1\n".into() },
        AgentFileUpdate { path: paths[1].clone(), after: build_deepseek_harness_credentials(None, "test-key").unwrap() },
    ];
    let err = prepare_config_updates("deepseek-harness", &paths, &before, &updates, true).unwrap_err();
    assert!(err.contains("top-level YAML array"), "unexpected error: {err}");

    let legacy_home = TestHome::new("harness-template-settings-mapping");
    let legacy_paths = harness_paths(&legacy_home);
    assert_eq!(legacy_paths[0], legacy_home.join(".dsh").join(DEEPSEEK_HARNESS_SETTINGS_FILE));
    reset_harness_template(&legacy_home);
    let legacy_doc = yaml_json(&read_text(&legacy_paths[0]));
    assert!(legacy_doc.is_object(), "legacy settings.yaml template must stay a mapping");
    assert_eq!(
        (&legacy_doc["llm-pi-ai"]["providers"][DEEPSEEK_HARNESS_PROVIDER_ID]["baseURL"], &legacy_doc["agent-default-model"]["model"]),
        (&json!("http://127.0.0.1:8317/v1"), &json!("vision"))
    );
}

#[test]
fn harness_state_rollback_and_catalog_state_reconciliation() {
    let rb_home = TestHome::new("harness-catalog-rollback");
    let m = models();
    apply(&rb_home, &m);
    let mut changed = m.clone();
    changed[0].input_modalities = Some(strs(&["text"]));
    let (paths, before, after) = prepare_deepseek_harness_configuration(&rb_home, 8317, "new-key", "vision", &changed).unwrap();
    let mut failed = false;
    let res = commit_config_with_writer(
        "deepseek-harness", &paths, &before, &after, "update", Some("vision".into()), None,
        &mut |client, images| {
            for image in images {
                if image.0 == paths[2] && !failed {
                    failed = true;
                    return Err("simulated failure".into());
                }
                write_config_images(client, &vec![image.clone()])?;
            }
            Ok(())
        },
    );
    assert!(res.is_err());
    assert_eq!(config_images(&paths).unwrap(), before);

    let tpl_home = TestHome::new("harness-catalog-template");
    let tpaths = harness_paths(&tpl_home);
    let tbefore = config_images(&tpaths).unwrap();
    let tafter = vec![
        (tpaths[0].clone(), Some(build_deepseek_harness_settings(None, "http://127.0.0.1:8317/v1", "vision", &m).unwrap().into_bytes())),
        (tpaths[1].clone(), Some(build_deepseek_harness_credentials(None, "test-key").unwrap().into_bytes())),
    ];
    commit_config("deepseek-harness", &tpaths, &tbefore, &tafter, "template", Some("vision".into())).unwrap();
    assert!(snap(&tpl_home, &m).models.iter().all(|x| x.configuration.is_empty()));
    let state_path = deepseek_harness_catalog_state_path(&tpaths).unwrap();
    assert!(state_path.is_file());
    commit_config("deepseek-harness", &tpaths, &tafter, &tafter, "restore", Some("vision".into())).unwrap();
    assert!(!state_path.exists());
    assert_eq!(snap(&tpl_home, &m).models[0].configuration["input"], json!(["text", "image"]));
}
