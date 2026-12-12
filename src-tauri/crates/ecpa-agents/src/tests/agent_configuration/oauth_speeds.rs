use super::*;

fn account_model(slug: &str, ultrafast: bool) -> Value {
    let mut tiers = vec![json!({"id":"priority", "name":"Fast", "description":"2x speed"})];
    if ultrafast {
        tiers.push(json!({"id":"ultrafast", "name":"Ultrafast", "description":"Fastest available"}));
    }
    json!({"slug":slug, "service_tiers":tiers, "default_service_tier":null,
           "base_instructions":"must not propagate", "context_window":1, "supported_reasoning_levels":["low"]})
}

async fn configured_catalog(accounts: &'static [&'static str]) -> Value {
    let (port, server) = spawn_mock_http(4 + accounts.len() * 2, move |path, request| {
        if path.starts_with("/v8/management/") {
            assert!(request.to_ascii_lowercase().contains("authorization: bearer management-test-key\r\n"));
        }
        let body = match path {
            "/v1/models" => json!({"data":[
                {"id":"gpt-6.2-sol", "owned_by":"openai"}, {"id":"gpt-6.2-astra", "owned_by":"openai"},
                {"id":"work/gpt-6.2-astra", "owned_by":"openai"}, {"id":"other/gpt-6.2-sol", "owned_by":"copilot"}
            ]}),
            "/v1/models?client_version=0.162.1" => json!({"models":[
                {"slug":"gpt-6.2-sol", "additional_speed_tiers":["fast", "ultrafast"]},
                {"slug":"gpt-6.2-astra", "additional_speed_tiers":["fast"]}
            ]}),
            "/v8/management/config.yaml" => return ("200 OK", "config-version: 8\n".to_string()),
            "/v8/management/credentials" => {
                let mut files = vec![
                    json!({"name":"disabled.json", "provider":"codex", "auth_index":"off", "disabled":true}),
                    json!({"name":"api.json", "provider":"codex", "auth_index":"api", "account_type":"api_key"}),
                    json!({"name":"other.json", "provider":"copilot", "auth_index":"other"}),
                ];
                files.extend(accounts.iter().map(|account| json!({
                    "name":format!("{account}.json"), "provider":"codex", "auth_index":account, "source":"file",
                    "id_token":{"plan_type":"pro", "chatgpt_account_id":format!("account-{account}")}
                })));
                json!({"files":files})
            }
            "/v8/management/credentials/models?name=500.json" => json!({"models":[
                {"id":"gpt-6.2-sol"}, {"id":"gpt-6.2-astra"}, {"id":"work/gpt-6.2-astra"}, {"id":"other/gpt-6.2-sol"}
            ]}),
            "/v8/management/credentials/models?name=200.json" | "/v8/management/credentials/models?name=failed.json" |
            "/v8/management/credentials/models?name=limited.json" =>
                json!({"models":[{"id":"gpt-6.2-sol"}, {"id":"gpt-6.2-astra"}]}),
            "/v8/management/requests/api-call" => {
                assert!(request.starts_with("POST "));
                let payload = parse_json(request.split_once("\r\n\r\n").unwrap().1);
                let account = payload["auth_index"].as_str().unwrap();
                assert!(accounts.contains(&account));
                assert_eq!(payload["method"], "GET");
                assert!(payload["url"].as_str().unwrap().starts_with("https://chatgpt.com/backend-api/codex/models?client_version="));
                assert_eq!(payload["header"]["Authorization"], "Bearer $TOKEN$");
                assert_eq!(payload["header"]["Chatgpt-Account-Id"], format!("account-{account}"));
                let catalog = json!({"models":[
                    account_model("gpt-6.2-sol", account != "limited"), account_model("gpt-6.2-astra", account == "500"),
                    account_model("upstream-only", true)
                ]});
                if account == "failed" { json!({"status_code":403, "body":"denied"}) }
                else { json!({"status_code":200, "body":catalog.to_string()}) }
            }
            _ => panic!("Unexpected request: {path}"),
        };
        ("200 OK", body.to_string())
    });
    let config = test_gui_config(port, "test-key");
    let prepared = fetch_agent_models_for_configuration(AgentClient::Codex, &config).await.unwrap();
    let catalog = prepared.codex_catalog.unwrap();
    assert!(!catalog.contains("must not propagate") && !catalog.contains("$TOKEN$"));
    assert!(accounts.iter().all(|account| !catalog.contains(&format!("account-{account}"))));
    let models = parse_json(&catalog)["models"].as_array().unwrap().clone();
    assert_eq!(models.len(), 4);
    let by_slug: serde_json::Map<_, _> = models.into_iter().map(|model| (model["slug"].as_str().unwrap().to_string(), model)).collect();
    server.join().unwrap();
    Value::Object(by_slug)
}

#[tokio::test]
async fn account_catalog_not_the_pro_label_controls_sol_and_astra_speeds() {
    for (accounts, astra, work) in [
        (&["200"][..], false, false), (&["500"][..], true, true),
        (&["500", "200"][..], false, true), (&["500", "failed"][..], false, true),
    ] {
        let models = configured_catalog(accounts).await;
        for (slug, has_ultrafast) in [("gpt-6.2-sol", true), ("gpt-6.2-astra", astra),
                                     ("work/gpt-6.2-astra", work), ("other/gpt-6.2-sol", false)] {
            let model = &models[slug];
            let expected = if has_ultrafast { json!(["fast", "ultrafast"]) } else { json!(["fast"]) };
            assert_eq!(model["additional_speed_tiers"], expected, "{accounts:?} {slug}");
            assert_eq!(model["service_tiers"][1]["id"] == "ultrafast", has_ultrafast);
            assert!(model["default_service_tier"].is_null());
            assert!(model["context_window"].as_u64().unwrap() > 1);
            assert!(model["supported_reasoning_levels"].as_array().unwrap().len() > 1);
        }
    }
}

#[tokio::test]
async fn restricted_account_can_remove_a_core_tier_even_if_another_lookup_fails() {
    let models = configured_catalog(&["failed", "limited"]).await;
    assert_eq!(models["gpt-6.2-sol"]["additional_speed_tiers"], json!(["fast"]));
}

#[tokio::test]
async fn explicit_public_tiers_and_provider_restrictions_take_precedence() {
    let (port, server) = spawn_mock_http(3, |path, _| match path {
        "/v1/models" => ("200 OK", r#"{"data":[
            {"id":"gpt-6.2-sol", "owned_by":"openai", "additional_speed_tiers":["fast"]},
            {"id":"gpt-6.2-astra", "owned_by":"openai"}, {"id":"compatible", "owned_by":"vendor"}
        ]}"#),
        "/v1/models?client_version=0.162.1" => ("200 OK", r#"{"models":[
            {"slug":"gpt-6.2-sol", "additional_speed_tiers":["fast", "ultrafast"]},
            {"slug":"gpt-6.2-astra", "service_tiers":[], "additional_speed_tiers":["fast", "ultrafast"]},
            {"slug":"compatible", "service_tiers":[]}
        ]}"#),
        "/v8/management/config.yaml" => ("200 OK", "config-version: 8\n"),
        _ => panic!("Unexpected request: {path}"),
    });
    let prepared = fetch_agent_models_for_configuration(AgentClient::Codex, &test_gui_config(port, "test-key")).await.unwrap();
    let catalog = parse_json(&prepared.codex_catalog.unwrap());
    for (slug, speeds) in [("gpt-6.2-sol", json!(["fast"])), ("gpt-6.2-astra", json!([])), ("compatible", json!(["fast"]))] {
        let model = catalog["models"].as_array().unwrap().iter().find(|model| model["slug"] == slug).unwrap();
        assert_eq!(model["additional_speed_tiers"], speeds);
    }
    server.join().unwrap();
}

#[tokio::test]
async fn listing_models_does_not_probe_oauth_accounts() {
    let (port, server) = spawn_mock_http(3, |path, _| match path {
        "/v1/models" => ("200 OK", r#"{"data":[{"id":"gpt-6.2-sol","owned_by":"openai"}]}"#),
        "/v1/models?client_version=0.162.1" => ("200 OK", r#"{"models":[{"slug":"gpt-6.2-sol","additional_speed_tiers":["fast","ultrafast"]}]}"#),
        "/v8/management/config.yaml" => ("200 OK", "config-version: 8\n"),
        _ => panic!("Unexpected request: {path}"),
    });
    let prepared = fetch_prepared_agent_models(AgentClient::Codex, &test_gui_config(port, "test-key")).await.unwrap();
    assert_eq!(parse_json(&prepared.codex_catalog.unwrap())["models"][0]["service_tiers"][1]["id"], "ultrafast");
    server.join().unwrap();
}
