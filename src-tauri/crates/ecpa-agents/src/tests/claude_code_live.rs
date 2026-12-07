use super::support::*;
use super::*;
use serde_json::json;

const TEST_URL: &str = "http://127.0.0.1:8317";

fn render_claude(existing: Option<&str>, model: &str, models: &[&str], mappings: Option<&ClaudeDesktopModelMappings>) -> String {
    build_claude_agent_config(existing, TEST_URL, "test-key", model, &test_agent_models(models), mappings).unwrap()
}

fn clear_claude_json(path: PathBuf) -> serde_json::Value {
    let cleared = prepare_claude_code_managed_removal(&[path], TEST_URL).unwrap();
    serde_json::from_slice(cleared[0].1.as_ref().unwrap()).unwrap()
}

#[test]
fn claude_code_compaction_percentage_is_written_and_round_trips() {
    let home = TestHome::new("compact-percentage");
    let mut mappings = ClaudeDesktopModelMappings::all("route-model");
    mappings.auto_compact_pct = 75;
    let rendered = render_claude(None, "route-model", &["route-model"], Some(&mappings));
    assert_eq!(parse_json(&rendered)["env"][CLAUDE_AUTOCOMPACT_PCT_OVERRIDE_ENV], "75");
    let path = home.write("settings.json", rendered);
    assert_eq!(inspect_claude_code_model_mappings(&path).unwrap().unwrap().auto_compact_pct, 75);
}

#[test]
fn claude_code_context_window_can_be_reduced_after_disabling_1m() {
    let mut mappings = ClaudeDesktopModelMappings::all("route-model");
    (mappings.opus_1m, mappings.max_context_tokens, mappings.startup_model) = (true, 1_000_000, Some("opus".into()));
    let extended = render_claude(None, "route-model", &["route-model"], Some(&mappings));
    (mappings.opus_1m, mappings.max_context_tokens) = (false, 200_000);
    let value = parse_json(&render_claude(Some(&extended), "route-model", &["route-model"], Some(&mappings)));
    assert_eq!(value["modelSettings"]["route-model"]["autoCompactWindow"], 200_000);
    assert!(value["modelSettings"].get("opus").is_none());
}

#[test]
fn claude_code_restore_restores_compaction_settings_and_preserves_unrelated_model_metadata() {
    let original = r#"{"autoCompactWindow":150000,"autoCompactEnabled":false,"modelSettings":{"route-model":{"autoCompactWindow":125000,"effortLevel":"low"},"user-model":{"autoCompactWindow":120000}}}"#;
    let generated = render_claude(Some(original), "route-model", &["route-model"], None);
    let restored = build_restored_claude_code_config(&generated, Some(original)).unwrap().unwrap();
    assert_eq!(parse_json(&restored), parse_json(original));
}

#[test]
fn claude_code_clear_removes_explicit_role_selection_and_preserves_user_model_metadata() {
    let home = TestHome::new("clear-explicit-role");
    let mut mappings = ClaudeDesktopModelMappings::all("route-model");
    (mappings.startup_model, mappings.subagent_model) = (Some("opus".into()), Some(String::new()));
    let rendered = render_claude(
        Some(r#"{"modelSettings":{"route-model":{"effortLevel":"low"},"user-model":{"autoCompactWindow":150000}}}"#),
        "route-model", &["route-model"], Some(&mappings),
    );
    let value = clear_claude_json(home.write("settings.json", rendered));
    assert!(value.get("model").is_none());
    assert_eq!(value["modelSettings"]["route-model"], json!({"effortLevel":"low"}));
    assert_eq!(value["modelSettings"]["user-model"], json!({"autoCompactWindow":150000}));
}

#[test]
fn claude_code_clears_old_windows_after_route_changes_and_custom_startup_on_close() {
    let home = TestHome::new("clear-changed-routes");
    let models = ["route-a", "route-b"];
    let first = render_claude(None, "route-a", &models, None);
    let mut mappings = ClaudeDesktopModelMappings::all("route-b");
    (mappings.startup_model, mappings.subagent_model) = (Some("custom-startup".into()), Some(String::new()));
    let updated = render_claude(Some(&first), "route-b", &models, Some(&mappings));
    assert!(parse_json(&updated)["modelSettings"].get("route-a").is_none());
    let path = home.write("settings.json", updated);
    assert_eq!(prepare_claude_code_managed_removal(&[path.clone()], TEST_URL).unwrap(), vec![(path, None)]);
}

#[test]
fn claude_code_clear_preserves_later_user_selection_and_its_context_window() {
    let home = TestHome::new("clear-user-model-edit");
    let mut mappings = ClaudeDesktopModelMappings::all("route-model");
    mappings.startup_model = Some("opus".into());
    let mut edited = parse_json(&render_claude(None, "route-model", &["route-model"], Some(&mappings)));
    edited["model"] = json!("sonnet");
    edited["modelSettings"]["sonnet"] = json!({"autoCompactWindow":150000});
    let value = clear_claude_json(home.write("settings.json", edited.to_string()));
    assert_eq!(value["model"], "sonnet");
    assert_eq!(value["modelSettings"]["sonnet"]["autoCompactWindow"], 150_000);
}

// The Node live runner provides only model IDs and a loopback observer URL.
// Real credentials stay in that runner's memory and never enter these fixtures.
#[test]
#[ignore = "invoked by tests/claude-code-live.cjs with isolated fixture paths"]
fn export_claude_code_live_configurations() {
    let request_path = std::env::var("EZCPA_CLAUDE_LIVE_REQUEST").expect("live request path");
    let output_path = std::env::var("EZCPA_CLAUDE_LIVE_OUTPUT").expect("live output path");
    let request: serde_json::Value = serde_json::from_slice(&fs::read(request_path).unwrap()).unwrap();
    let models: Vec<AgentModelOption> = serde_json::from_value(request["models"].clone()).unwrap();
    let base_url = request["baseUrl"].as_str().unwrap();
    let (mut outputs, mut previous) = (Vec::new(), std::collections::BTreeMap::<String, String>::new());
    for case in request["cases"].as_array().unwrap() {
        let mappings: ClaudeDesktopModelMappings = serde_json::from_value(case["mappings"].clone()).unwrap();
        let resolved = resolve_claude_code_model_mappings(
            AgentClient::ClaudeCode, &models, &mappings.sonnet, Some(mappings.clone()),
        ).unwrap().unwrap();
        let existing = case.get("existingFrom").and_then(serde_json::Value::as_str)
            .and_then(|id| previous.get(id).cloned())
            .or_else(|| case.get("existing").filter(|v| !v.is_null()).map(ToString::to_string));
        let rendered = build_claude_agent_config(
            existing.as_deref(), base_url, "isolated-live-test", &resolved.sonnet, &models, Some(&resolved),
        ).unwrap();
        let settings = parse_json(&rendered);
        previous.insert(case["id"].as_str().unwrap().to_string(), rendered);
        outputs.push(json!({ "id": case["id"], "settings": settings }));
    }
    fs::write(output_path, serde_json::to_vec_pretty(&outputs).unwrap()).unwrap();
}
