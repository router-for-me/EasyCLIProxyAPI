use super::*;
use serde_json::json;
use std::path::PathBuf;

fn assert_oauth_flow(providers: &[&str], expected_key: &str, webui: bool) {
    for provider in providers {
        let key = normalize_management_oauth_provider(provider).unwrap();
        assert_eq!(key, expected_key);
        assert_eq!(management_oauth_uses_webui_callback(&key), webui);
    }
}

#[tokio::test]
async fn cancellation_drops_stalled_requests_and_preserves_other_requests() {
    let (id, other) = (prepare_management_request().unwrap(), prepare_management_request().unwrap());
    let ((started, ready), (dropped, done)) = (tokio::sync::oneshot::channel(), tokio::sync::oneshot::channel());
    struct DropNotice(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for DropNotice {
        fn drop(&mut self) { let _ = self.0.take().unwrap().send(()); }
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
    assert_eq!(tokio::time::timeout(Duration::from_secs(1), task).await.unwrap().unwrap().unwrap_err(), "Management API request cancelled");
    done.await.unwrap();
    assert!(!REQUESTS.lock().unwrap().contains_key(&id));
    assert!(REQUESTS.lock().unwrap().contains_key(&other));
    assert!(cancellable_management_request(Some(other.clone()), async { Err("offline".into()) }).await.is_err());
    assert!(!REQUESTS.lock().unwrap().contains_key(&other));
}

#[tokio::test]
async fn cancellation_before_dispatch_never_polls_the_http_operation() {
    let id = prepare_management_request().unwrap();
    cancel_management_request(id.clone()).unwrap();
    cancel_management_request(id.clone()).unwrap();
    let result = cancellable_management_request(Some(id), async { panic!("cancelled HTTP request must not be sent") }).await;
    assert_eq!(result.unwrap_err(), "Management API request cancelled");
}

#[test]
fn v8_yaml_body_is_raw_text_and_config_values_remain_json() {
    let client = reqwest::Client::new();
    let build = |path: &str, body| management_request_body(client.put(format!("http://127.0.0.1/v8/management{path}")), path, body);
    let yaml = "config-version: 8\naccess: {api-keys: [test-client]}\n";
    let req = build("/config.yaml", json!(yaml)).unwrap().build().unwrap();
    assert_eq!(req.headers()["Content-Type"], "application/yaml");
    assert_eq!(req.body().unwrap().as_bytes().unwrap(), yaml.as_bytes());

    for value in [serde_json::Value::Null, json!(false), json!(0), json!([]), json!({}), json!("direct")] {
        let req = build("/config/requests/proxy-url", value.clone()).unwrap().build().unwrap();
        assert_eq!(req.headers()["Content-Type"], "application/json");
        assert_eq!(serde_json::from_slice::<serde_json::Value>(req.body().unwrap().as_bytes().unwrap()).unwrap(), value);
    }
    assert!(build("/config.yaml", json!({})).is_err());
}

#[test]
fn v8_requests_distinguish_explicit_null_from_an_absent_body() {
    let absent: ManagementRequest = serde_json::from_value(json!({"method": "GET", "path": "/config"})).unwrap();
    let explicit: ManagementRequest = serde_json::from_value(json!({"method": "PUT", "path": "/config/requests/payload", "body": null})).unwrap();
    assert!(absent.body.is_none());
    assert_eq!(explicit.body, Some(serde_json::Value::Null));
}

#[test]
fn plugin_oauth_preserves_literal_provider_ids_without_builtin_aliases() {
    for provider in ["grok", "cognition", "anti-gravity", "anthropic", "custom-sso"] {
        assert_eq!(normalize_oauth_request_provider(provider, true).unwrap(), provider);
    }
    assert_eq!(normalize_oauth_request_provider(" Custom-SSO ", true).unwrap(), "custom-sso");
    for provider in ["", "custom_sso", "custom/sso", "custom.sso", "custom sso"] {
        assert!(normalize_oauth_request_provider(provider, true).is_err());
    }
}

#[test]
fn builtin_oauth_retains_aliases_when_plugin_provider_is_not_requested() {
    for (provider, expected) in [
        ("grok", "xai"), ("cognition", "devin"), ("anti-gravity", "antigravity"),
        ("anthropic", "claude"), ("custom_sso", "custom-sso"),
    ] {
        assert_eq!(normalize_oauth_request_provider(provider, false).unwrap(), expected);
    }
}

#[test]
fn oauth_start_error_identifies_busy_local_codex_callback_port() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let error = format_management_error(500, r#"{"error":"failed to start callback server"}"#);
    let detail = oauth_start_error(error.clone(), Some(port));
    assert!(detail.contains(&format!("port {port} is already in use")), "{detail}");
    assert!(detail.contains("try again"));
    assert_eq!(oauth_start_error(error.clone(), None), error);
    let other = format_management_error(500, r#"{"error":"failed to load credentials"}"#);
    assert_eq!(oauth_start_error(other.clone(), Some(port)), other);
    drop(listener);
    assert_eq!(oauth_start_error(error.clone(), Some(port)), error);
}

#[test]
fn management_errors_include_v8_validation_details() {
    for (status, body, expected) in [
        (400, r#"{"error":"invalid_config","message":"field name not found in type config.CodexKey"}"#, "Management API error (400): invalid_config: field name not found in type config.CodexKey"),
        (404, r#"{"error":"not_found"}"#, "Management API error (404): not_found"),
        (404, r#"{"error":"not_found","message":"not_found"}"#, "Management API error (404): not_found"),
        (400, r#"{"error":" ","message":"validation failed"}"#, "Management API error (400): validation failed"),
        (502, "gateway unavailable", "Management API error (502): gateway unavailable"),
        (500, "", "Management API error (500)"),
    ] {
        assert_eq!(format_management_error(status, body), expected);
    }
}

#[test]
fn devin_oauth_uses_the_management_callback_flow() {
    assert_oauth_flow(&["Devin", " cognition "], "devin", true);
}

#[test]
fn meta_oauth_uses_the_device_flow() {
    assert_oauth_flow(&["Meta", " muse "], "meta", false);
}

#[test]
fn copilot_oauth_uses_the_device_flow() {
    assert_oauth_flow(&["Copilot", " github-copilot ", "github_copilot"], "copilot", false);
}

#[test]
fn oauth_start_preserves_device_authorization_fields_for_the_frontend() {
    let payload: OAuthStartApiResponse = serde_json::from_value(json!({
        "status": "ok", "url": " https://auth.meta.com/device ", "state": " meta-device-state ",
        "user_code": " ABCD-EFGH ", "flow": "device", "expires_in": 900,
    })).unwrap();
    let value = serde_json::to_value(normalize_oauth_start_response(payload).unwrap()).unwrap();
    assert_eq!(value, json!({
        "url": "https://auth.meta.com/device", "state": "meta-device-state",
        "userCode": "ABCD-EFGH", "flow": "device", "expiresIn": 900, "opened": false, "openError": null,
    }));
}

#[test]
fn oauth_start_keeps_device_metadata_optional_for_existing_providers() {
    for extra in [json!({}), json!({"user_code": " ", "flow": " ", "expires_in": 0})] {
        let mut payload = json!({"url": "https://example.com/oauth", "state": "oauth-state"});
        payload.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let result = normalize_oauth_start_response(serde_json::from_value(payload).unwrap()).unwrap();
        assert!(result.user_code.is_none() && result.flow.is_none() && result.expires_in.is_none());
    }
}

#[test]
fn core_logs_follow_the_default_auth_directory() {
    let base_dir = PathBuf::from("test-base");
    assert_eq!(core_logs_dir_path("../oauth", &base_dir.join("cpa-core")).unwrap(), base_dir.join("oauth").join("logs"));
}

#[test]
fn core_logs_follow_a_custom_auth_directory() {
    let install_dir = PathBuf::from("test-base").join("cpa-core");
    assert_eq!(core_logs_dir_path("custom-auth", &install_dir).unwrap(), install_dir.join("custom-auth").join("logs"));
}
