use super::*;
use std::path::PathBuf;

#[tokio::test]
async fn cancellation_drops_stalled_requests_and_preserves_other_requests() {
    let id = prepare_management_request().unwrap();
    let other = prepare_management_request().unwrap();
    let (started, ready) = tokio::sync::oneshot::channel();
    let (dropped, done) = tokio::sync::oneshot::channel();
    struct DropNotice(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for DropNotice {
        fn drop(&mut self) {
            let _ = self.0.take().unwrap().send(());
        }
    }
    let task_id = id.clone();
    let task = tokio::spawn(async move {
        cancellable_management_request(Some(task_id), async move {
            let _notice = DropNotice(Some(dropped));
            let _ = started.send(());
            std::future::pending().await
        })
        .await
    });
    ready.await.unwrap();
    cancel_management_request(id.clone()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.unwrap_err(), "Management API request cancelled");
    done.await.unwrap();
    assert!(!REQUESTS.lock().unwrap().contains_key(&id));
    assert!(REQUESTS.lock().unwrap().contains_key(&other));
    // Normal errors also release reservations.
    assert!(cancellable_management_request(Some(other.clone()), async {
        Err("offline".into())
    })
    .await
    .is_err());
    assert!(!REQUESTS.lock().unwrap().contains_key(&other));
}

#[tokio::test]
async fn cancellation_before_dispatch_never_polls_the_http_operation() {
    let id = prepare_management_request().unwrap();
    cancel_management_request(id.clone()).unwrap();
    cancel_management_request(id.clone()).unwrap();
    let result = cancellable_management_request(Some(id), async {
        panic!("cancelled HTTP request must not be sent");
    })
    .await;
    assert_eq!(result.unwrap_err(), "Management API request cancelled");
}

#[test]
fn v8_yaml_body_is_raw_text_and_config_values_remain_json() {
    let client = reqwest::Client::new();
    let yaml = "config-version: 8\naccess: {api-keys: [test-client]}\n";
    let request = management_request_body(
        client.put("http://127.0.0.1/v8/management/config.yaml"),
        "/config.yaml",
        serde_json::json!(yaml),
    )
    .unwrap()
    .build()
    .unwrap();
    assert_eq!(request.headers()["Content-Type"], "application/yaml");
    assert_eq!(request.body().unwrap().as_bytes().unwrap(), yaml.as_bytes());

    for value in [
        serde_json::Value::Null,
        serde_json::json!(false),
        serde_json::json!(0),
        serde_json::json!([]),
        serde_json::json!({}),
        serde_json::json!("direct"),
    ] {
        let request = management_request_body(
            client.put("http://127.0.0.1/v8/management/config/requests/proxy-url"),
            "/config/requests/proxy-url",
            value.clone(),
        )
        .unwrap()
        .build()
        .unwrap();
        assert_eq!(request.headers()["Content-Type"], "application/json");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(request.body().unwrap().as_bytes().unwrap()).unwrap(),
            value,
        );
    }
    assert!(management_request_body(
        client.put("http://127.0.0.1/v8/management/config.yaml"),
        "/config.yaml",
        serde_json::json!({}),
    )
    .is_err());
}

#[test]
fn v8_requests_distinguish_explicit_null_from_an_absent_body() {
    let absent: ManagementRequest = serde_json::from_value(serde_json::json!({
        "method": "GET", "path": "/config",
    }))
    .unwrap();
    let explicit: ManagementRequest = serde_json::from_value(serde_json::json!({
        "method": "PUT", "path": "/config/requests/payload", "body": null,
    }))
    .unwrap();
    assert!(absent.body.is_none());
    assert_eq!(explicit.body, Some(serde_json::Value::Null));
}

#[test]
fn plugin_oauth_preserves_literal_provider_ids_without_builtin_aliases() {
    for provider in [
        "grok",
        "cognition",
        "anti-gravity",
        "anthropic",
        "custom-sso",
    ] {
        assert_eq!(
            normalize_oauth_request_provider(provider, true).unwrap(),
            provider
        );
    }
    assert_eq!(
        normalize_oauth_request_provider(" Custom-SSO ", true).unwrap(),
        "custom-sso"
    );
    for provider in ["", "custom_sso", "custom/sso", "custom.sso", "custom sso"] {
        assert!(normalize_oauth_request_provider(provider, true).is_err());
    }
}

#[test]
fn builtin_oauth_retains_aliases_when_plugin_provider_is_not_requested() {
    for (provider, expected) in [
        ("grok", "xai"),
        ("cognition", "devin"),
        ("anti-gravity", "antigravity"),
        ("anthropic", "claude"),
        ("custom_sso", "custom-sso"),
    ] {
        assert_eq!(
            normalize_oauth_request_provider(provider, false).unwrap(),
            expected
        );
    }
}

#[test]
fn management_errors_include_v8_validation_details() {
    assert_eq!(
        format_management_error(400, r#"{"error":"invalid_config","message":"field name not found in type config.CodexKey"}"#),
        "Management API error (400): invalid_config: field name not found in type config.CodexKey"
    );
    for body in [
        r#"{"error":"not_found"}"#,
        r#"{"error":"not_found","message":"not_found"}"#,
    ] {
        assert_eq!(
            format_management_error(404, body),
            "Management API error (404): not_found"
        );
    }
    assert_eq!(
        format_management_error(400, r#"{"error":" ","message":"validation failed"}"#),
        "Management API error (400): validation failed"
    );
    assert_eq!(
        format_management_error(502, "gateway unavailable"),
        "Management API error (502): gateway unavailable"
    );
    assert_eq!(format_management_error(500, ""), "Management API error (500)");
}

#[test]
fn devin_oauth_uses_the_management_callback_flow() {
    for provider in ["Devin", " cognition "] {
        let key = normalize_management_oauth_provider(provider).unwrap();
        assert_eq!(key, "devin");
        assert!(management_oauth_uses_webui_callback(&key));
    }
}

#[test]
fn meta_oauth_uses_the_device_flow() {
    for provider in ["Meta", " muse "] {
        let key = normalize_management_oauth_provider(provider).unwrap();
        assert_eq!(key, "meta");
        assert!(!management_oauth_uses_webui_callback(&key));
    }
}

#[test]
fn copilot_oauth_uses_the_device_flow() {
    for provider in ["Copilot", " github-copilot ", "github_copilot"] {
        let key = normalize_management_oauth_provider(provider).unwrap();
        assert_eq!(key, "copilot");
        assert!(!management_oauth_uses_webui_callback(&key));
    }
}

#[test]
fn oauth_start_preserves_device_authorization_fields_for_the_frontend() {
    let payload = serde_json::from_value::<OAuthStartApiResponse>(serde_json::json!({
        "status": "ok",
        "url": " https://auth.meta.com/device ",
        "state": " meta-device-state ",
        "user_code": " ABCD-EFGH ",
        "flow": "device",
        "expires_in": 900,
    }))
    .unwrap();
    let result = normalize_oauth_start_response(payload).unwrap();
    let value = serde_json::to_value(result).unwrap();

    assert_eq!(value["url"], "https://auth.meta.com/device");
    assert_eq!(value["state"], "meta-device-state");
    assert_eq!(value["userCode"], "ABCD-EFGH");
    assert_eq!(value["flow"], "device");
    assert_eq!(value["expiresIn"], 900);
    assert_eq!(value["opened"], false);
    assert!(value["openError"].is_null());
}

#[test]
fn oauth_start_keeps_device_metadata_optional_for_existing_providers() {
    for extra in [serde_json::json!({}), serde_json::json!({
        "user_code": " ", "flow": " ", "expires_in": 0,
    })] {
        let mut payload = serde_json::json!({
            "url": "https://example.com/oauth",
            "state": "oauth-state",
        });
        payload
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let result = normalize_oauth_start_response(
            serde_json::from_value::<OAuthStartApiResponse>(payload).unwrap(),
        )
        .unwrap();

        assert!(result.user_code.is_none());
        assert!(result.flow.is_none());
        assert!(result.expires_in.is_none());
    }
}

#[test]
fn core_logs_follow_the_default_auth_directory() {
    let base_dir = PathBuf::from("test-base");
    let install_dir = base_dir.join("cpa-core");

    assert_eq!(
        core_logs_dir_path("../oauth", &install_dir).unwrap(),
        base_dir.join("oauth").join("logs")
    );
}

#[test]
fn core_logs_follow_a_custom_auth_directory() {
    let install_dir = PathBuf::from("test-base").join("cpa-core");
    let auth_dir = PathBuf::from("custom-auth");

    assert_eq!(
        core_logs_dir_path(auth_dir.to_str().unwrap(), &install_dir).unwrap(),
        install_dir.join(auth_dir).join("logs")
    );
}
