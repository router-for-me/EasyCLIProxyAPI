use super::*;
use serde_json::json;

fn change(content: &str, path: &str, value: Json, remove: bool) -> ExtendedConfigChange {
    let view = view_of(content);
    let path = parts(path);
    let current = at(&view, &path);
    ExtendedConfigChange { path, value, remove, expected: current.cloned().unwrap_or(Json::Null), expected_exists: current.is_some() }
}

fn view_of(content: &str) -> Json {
    extended_config_view(&serde_norway::from_str(content).unwrap()).unwrap()
}

fn set_ch(content: &str, path: &str, value: Json) -> ExtendedConfigChange { change(content, path, value, false) }
fn rm_ch(content: &str, path: &str) -> ExtendedConfigChange { change(content, path, Json::Null, true) }
fn patch_ok(content: &str, path: &str, value: Json) -> (String, ExtendedConfigResult) {
    prepare_extended_patch(content, &[set_ch(content, path, value)]).unwrap_or_else(|e| panic!("{path}: {e}"))
}
fn patch_rm(content: &str, path: &str) -> (String, ExtendedConfigResult) {
    prepare_extended_patch(content, &[rm_ch(content, path)]).unwrap_or_else(|e| panic!("rm {path}: {e}"))
}
fn patch_err(content: &str, path: &str, value: Json) {
    assert!(prepare_extended_patch(content, &[set_ch(content, path, value)]).is_err(), "{path}");
}
fn parse_yaml(s: &str) -> serde_norway::Value { serde_norway::from_str(s).unwrap() }

#[test]
fn image_generation_user_choice_survives_startup_including_enable_and_reset() {
    for initial in [
        "config-version: 8\nmultimedia: {disable-image-generation: false}\napi-keys: {codex: [{name: relay, keys: [{api-key: test-key}]}]}\n",
        "disable-image-generation: false\ncodex-api-key: [{api-key: test-key}]\n",
    ] {
        for (value, remove) in [(json!(false), false), (json!(true), false), (json!("chat"), false), (json!("passthrough"), false), (Json::Null, true)] {
            let edits = vec![change(initial, "multimedia/disable-image-generation", value.clone(), remove)];
            let (saved, _) = prepare_extended_patch(initial, &edits).unwrap();
            let mut config = GuiConfigFile::default();
            assert!(record_image_generation_preference(&mut config, &edits));
            assert!(!record_image_generation_preference(&mut config, &edits));
            let restarted = merge_core_config_yaml(initial, Some(&saved), &config).unwrap();
            let view = view_of(&restarted);
            assert_eq!(at(&view, &parts("multimedia/disable-image-generation")), (!remove).then_some(&value));
        }
    }
    let initial = "config-version: 8\nplugins: {enabled: false}\n";
    let mut config = GuiConfigFile::default();
    assert!(!record_image_generation_preference(&mut config, &[set_ch(initial, "plugins/enabled", json!(true))]));
    assert!(!config.image_generation_user_selected);
}

#[test]
fn extended_view_preserves_native_false_zero_empty_and_turn_secrets() {
    let view = view_of(
        "config-version: 8\ncodex:\n  response-steering: true\n  optimize-multi-agent-v2: true\n  live-media-relay:\n    max-sessions: 7\n    ice-servers: [{urls: ['turn:example'], username: user, credential: 'secret-value'}]\noauth:\n  providers:\n    codex:\n      response-steering: false\n      live-media-relay: {max-sessions: 0, public-ip: ''}\nclient: {codex: {optimize-multi-agent-v2: false}}\n",
    );
    let codex = &view["oauth"]["providers"]["codex"];
    assert_eq!(codex["response-steering"], false);
    assert_eq!(codex["live-media-relay"]["max-sessions"], 0);
    assert_eq!(codex["live-media-relay"]["public-ip"], "");
    assert_eq!(codex["live-media-relay"]["ice-servers"][0]["credential"], "secret-value");
    assert_eq!(view["client"]["codex"]["optimize-multi-agent-v2"], false);
    assert!(view.get("codex").is_none());
}

#[test]
fn codex_compatibility_switches_default_on_only_when_missing() {
    let view = view_of("config-version: 8\nclient: {codex: {enable-apply-patch: false}}\n");
    assert_eq!(view["client"]["codex"]["enable-apply-patch"], false);
    assert_eq!(view["client"]["codex"]["optimize-multi-agent-v2"], true);

    let legacy_view = view_of("codex:\n  enable-apply-patch: false\n  optimize-multi-agent-v2: false\n");
    assert_eq!(legacy_view["client"]["codex"]["enable-apply-patch"], false);
    assert_eq!(legacy_view["client"]["codex"]["optimize-multi-agent-v2"], false);

    let legacy_base = "port: 8317\n";
    let (rendered, result) = patch_ok(legacy_base, "client/codex/enable-apply-patch", json!(false));
    assert_eq!(parse_yaml(&rendered)["codex"]["enable-apply-patch"], false);
    assert_eq!(result.config["client"]["codex"]["enable-apply-patch"], false);
    assert_eq!(result.config["client"]["codex"]["optimize-multi-agent-v2"], true);
}

#[test]
fn extended_patch_preserves_comments_provider_groups_and_credentials() {
    let content = "# keep heading\nconfig-version: 8\nserver: {host: '', port: 8317}\napi-keys: {codex: [{name: group, keys: [{api-key: upstream-secret}]}]}\noauth:\n  providers:\n    codex:\n      live-media-relay:\n        enabled: false # preserve hint\n        ice-servers: [{urls: ['turn:example'], username: user, credential: 'turn-secret'}]\n";
    let changes = [set_ch(content, "oauth/providers/codex/response-steering", json!(true)), set_ch(content, "management/allow-remote", json!(true))];
    let (rendered, result) = prepare_extended_patch(content, &changes).unwrap();
    assert!(rendered.contains("# keep heading") && rendered.contains("# preserve hint"));
    assert_eq!(result.config["api-keys"]["codex"][0]["keys"][0]["api-key"], "upstream-secret");
    assert_eq!(result.config["oauth"]["providers"]["codex"]["live-media-relay"]["ice-servers"][0]["credential"], "turn-secret");
    assert!(result.restart_required);
}

#[test]
fn extended_conflicting_or_invalid_batches_are_rejected() {
    let content = "config-version: 8\nplugins: {enabled: false}\n";
    let valid = set_ch(content, "plugins/enabled", json!(true));
    assert!(prepare_extended_patch(content, &[valid.clone(), set_ch(content, "server/port", json!(2))]).is_err());
    let mut stale = valid.clone();
    stale.expected = json!(true);
    assert!(prepare_extended_patch(content, &[stale]).unwrap_err().contains("changed externally"));
    for (path, value) in [
        ("plugins/enabled", json!({})),
        ("oauth/providers/codex/unknown", json!("x")),
        ("multimedia/disable-image-generation", json!("bad")),
        ("credentials/concurrency/max-limit", json!(-1)),
        ("oauth/model-alias/plugin-x", json!("bad")),
    ] {
        patch_err(content, path, value);
    }
    assert!(prepare_extended_patch("bad: [yaml", &[valid]).is_err());
}

#[test]
fn extended_subtrees_preserve_revisions_and_validate_new_values() {
    let content = "config-version: 8\ncredentials:\n  concurrency: {lifecycle-config-revision: 7, max-limit: 12}\n";
    let (_, res) = patch_ok(content, "credentials/concurrency", json!({"lifecycle-config-revision":7,"max-limit":20}));
    assert_eq!(res.config["credentials"]["concurrency"]["lifecycle-config-revision"], 7);
    assert!(prepare_extended_patch(content, &[rm_ch(content, "credentials/concurrency")]).is_err());
    patch_err(content, "credentials/concurrency", json!({"lifecycle-config-revision":8,"max-limit":20}));
}

#[test]
fn extended_legacy_provider_subtree_changes_preserve_client_flags() {
    let content = "codex:\n  optimize-multi-agent-v2: true # client flag\n  response-steering: true\n  live-media-relay: {enabled: false}\nclaude-header-defaults: {user-agent: old}\n";
    let (rendered, result) = patch_ok(content, "oauth/providers", json!({"claude":{"header-defaults":{"user-agent":"new"}}}));
    let doc = parse_yaml(&rendered);
    assert_eq!(doc["codex"]["optimize-multi-agent-v2"], true);
    assert!(doc["codex"].get("response-steering").is_none());
    assert_eq!(doc["claude-header-defaults"]["user-agent"], "new");
    assert_eq!(result.config["client"]["codex"]["optimize-multi-agent-v2"], true);
}

#[test]
fn extended_mixed_remove_does_not_resurrect_legacy_fallback() {
    let content = "config-version: 8\ncodex: {response-steering: true, live-media-relay: {enabled: true}}\noauth: {providers: {codex: {response-steering: false, live-media-relay: {enabled: false}}}}\n";
    let (rendered, result) = patch_rm(content, "oauth/providers/codex");
    assert!(at(&result.config, &parts("oauth/providers/codex")).is_none());
    assert!(!rendered.contains("response-steering"));
}

#[test]
fn extended_empty_maps_and_disjoint_external_changes_survive() {
    let original = "config-version: 8\nplugins: {configs: {example: {enabled: true}}}\n";
    let empty = set_ch(original, "plugins/configs", json!({}));
    let disk = format!("{original}custom-extension: {{untouched: true}}\n");
    let (_, result) = prepare_extended_patch(&disk, &[empty]).unwrap();
    assert_eq!(result.config["plugins"]["configs"], json!({}));
    assert_eq!(result.config["custom-extension"]["untouched"], true);
}

#[test]
fn extended_dynamic_plugin_channels_and_ice_are_writable() {
    let content = "config-version: 8\n";
    let changes = [
        set_ch(content, "oauth/model-alias/plugin-example", json!([{"name":"upstream","alias":"client","fork":false}])),
        set_ch(content, "oauth/settings/meta", json!([{"name":"muse","max-context-length":524288}])),
        set_ch(content, "oauth/providers/codex/live-media-relay", json!({"max-sessions":2,"udp-port-min":10000,"udp-port-max":10003,"ice-servers":[{"urls":["turn:example"],"username":"","credential":"secret"}]})),
    ];
    let (_, result) = prepare_extended_patch(content, &changes).unwrap();
    assert_eq!(result.config["oauth"]["model-alias"]["plugin-example"][0]["fork"], false);
    patch_err(content, "oauth/providers/codex/live-media-relay", json!({"max-sessions":2,"udp-port-min":10000,"udp-port-max":10002}));
}

#[test]
fn extended_validates_network_duration_payload_and_alias_values() {
    let content = "config-version: 8\n";
    let timeout = parts("oauth/providers/codex/stream-bootstrap-timeout");
    assert!(validate_string(&timeout, "15") && validate_string(&timeout, "") && !validate_string(&timeout, "999999999999999999"));
    for (path, value) in [
        ("observability/pprof/addr", json!("bad-address")),
        ("oauth/providers/codex/live-media-relay/public-ip", json!("example.com")),
        ("oauth/providers/codex/live-media-relay/ice-servers", json!([{"urls":["https://example.com"]}])),
        ("multimedia/video-result-auth-cache-ttl", json!("tomorrow")),
        ("multimedia/gpt-image-2-base-model", json!("claude-model")),
        ("credentials/concurrency/cpa-heartbeat-timeout", json!("0s")),
        ("credentials/concurrency/busy-retry-min", json!("1.1ms")),
        ("credentials/concurrency/release-flush-interval", json!("3s")),
        ("credentials/in-flight/snapshot-interval", json!("4s")),
        ("credentials/in-flight/max-part-count", json!(1)),
        ("requests/payload/override-raw", json!([{"models":[{"name":"gpt-*"}],"params":{"x":"not-json"}}])),
        ("requests/payload/filter", json!([{"models":[{"name":"gpt-*"}],"params":{"x":true}}])),
        ("requests/payload/default", json!([{"models":[{"name":"gpt-*","headers":["bad"]}],"params":{"x":1}}])),
        ("oauth/model-alias/plugin-x", json!([{"name":"model","alias":" "}])),
        ("oauth/auth-dir", json!("")),
    ] {
        patch_err(content, path, value);
    }
    for (path, value) in [
        ("observability/pprof/addr", json!("[::1]:8316")),
        ("oauth/providers/codex/live-media-relay/public-ip", json!("")),
        ("multimedia/video-result-auth-cache-ttl", json!("1h30m")),
        ("oauth/providers/codex/stream-bootstrap-timeout", json!("unlimited")),
        ("oauth/providers/codex/stream-bootstrap-timeout", json!("20s")),
        ("requests/payload/override-raw", json!([{"models":[{"name":"gpt-*"}],"params":{"object":{"x":true},"number":123,"bool":false,"encoded":"{\"valid\":true}"}}])),
        ("requests/payload/filter", json!([{"models":[{"name":"gpt-*"}],"params":["tools.0"]}])),
        ("oauth/settings/meta", json!([{"name":"muse","max-context-length":0}])),
        ("oauth/auth-dir", json!("~/custom-oauth")),
        ("plugins/store-auth", json!([{"match":"https://example.com/", "type":"none", "apply-to":["metadata"]}, {"match":"https://example.org/", "apply-to":[]}])),
    ] {
        patch_ok(content, path, value);
    }
}

#[test]
fn extended_tos_pause_window_accepts_durations_and_disable_spellings() {
    let path = parts("oauth/providers/antigravity/tos-pause-window");
    for v in ["", "0", "off", "OFF", "false", "none", "disabled", "6h", "30m", "1h30m", "-1h", "0s", "0m", "1us", "1ns", "300ms", "+1h", "2562047h"] {
        assert!(validate_string(&path, v), "{v}");
    }
    for v in ["abc", "6x", "6H", "6S", "1d", "15", "6h 30m", "tomorrow", "1e300s", "999999999999999h", "2562048h"] {
        assert!(!validate_string(&path, v), "{v}");
    }
    let content = "config-version: 8\n";
    let key = path.join("/");
    assert_eq!(patch_ok(content, &key, json!("6h")).1.config["oauth"]["providers"]["antigravity"]["tos-pause-window"], "6h");
    patch_err(content, &key, json!("abc"));
}

#[test]
fn extended_sensitive_patterns_replace_requires_ordered_pattern_rules() {
    let path = "oauth/providers/antigravity/sensitive-patterns-replace";
    let content = "config-version: 8\n";
    let rules = json!([{"pattern": "(?m)^RFC 2119[^\\n]*\\n?", "replacement": ""}, {"pattern": "internal-only", "replacement": "Assistant"}]);
    let saved = patch_ok(content, path, rules).1.config["oauth"]["providers"]["antigravity"]["sensitive-patterns-replace"].as_array().unwrap().clone();
    assert_eq!((saved.len(), &saved[0]["replacement"], &saved[1]["replacement"]), (2, &json!(""), &json!("Assistant")));
    for rejected in [
        json!("not-a-list"),
        json!([{"replacement": "x"}]),
        json!([{"pattern": "   "}]),
        json!([{"pattern": "bad\u{0007}"}]),
        json!([{"pattern": "ok", "replacement": 1}]),
        json!([{"pattern": "ok", "unexpected": true}]),
    ] {
        patch_err(content, path, rejected);
    }
    patch_err(content, &format!("{path}/0/pattern"), json!("only-pattern"));
}

#[test]
fn extended_session_affinity_rebind_accepts_never() {
    let content = "config-version: 8\n";
    for value in ["any", "quota", "never"] {
        patch_ok(content, "routing/session-affinity-rebind-on", json!(value));
    }
    patch_err(content, "routing/session-affinity-rebind-on", json!("sometimes"));
}

#[test]
fn extended_deleting_empty_native_object_removes_hidden_legacy_fallback() {
    let content = "config-version: 8\ncodex: {response-steering: true, optimize-multi-agent-v2: true}\noauth: {providers: {codex: {}}}\n";
    let (_, result) = patch_rm(content, "oauth/providers/codex");
    assert!(at(&result.config, &parts("oauth/providers/codex")).is_none());
    assert_eq!(result.config["client"]["codex"]["optimize-multi-agent-v2"], true);
}

#[test]
fn extended_auth_directory_edit_marks_restart_and_removes_legacy_value() {
    let content = "config-version: 8\nauth-dir: old\noauth: {auth-dir: current}\n";
    let (rendered, result) = patch_ok(content, "oauth/auth-dir", json!("~/selected"));
    assert!(result.restart_required);
    assert_eq!(result.config["oauth"]["auth-dir"], "~/selected");
    assert!(parse_yaml(&rendered).get("auth-dir").is_none());
}

#[test]
fn extended_github_token_is_writable_in_native_and_legacy_layouts() {
    let native = "config-version: 8\nserver: {port: 8317}\n";
    let (rendered, result) = patch_ok(native, "server/github-token", json!("github-secret"));
    assert_eq!(result.config["server"]["github-token"], "github-secret");
    let doc = parse_yaml(&rendered);
    assert_eq!((&doc["server"]["github-token"], &doc["server"]["port"]), (&serde_norway::Value::String("github-secret".into()), &serde_norway::Value::Number(8317.into())));

    let configured = "config-version: 8\nserver: {github-token: kept-secret}\nplugins: {enabled: false}\n";
    assert_eq!(parse_yaml(&patch_ok(configured, "plugins/enabled", json!(true)).0)["server"]["github-token"], "kept-secret");

    let legacy = "port: 8317\ngithub-token: old-secret\n";
    assert_eq!(view_of(legacy)["server"]["github-token"], "old-secret");
    let doc = parse_yaml(&patch_ok(legacy, "server/github-token", json!("new-secret")).0);
    assert_eq!(doc["github-token"], "new-secret");
    assert!(doc.get("server").is_none());
    assert!(parse_yaml(&patch_rm(legacy, "server/github-token").0).get("github-token").is_none());
}

#[test]
fn extended_restart_hint_distinguishes_live_updates_from_startup_settings() {
    let content = "config-version: 8\n";
    for (path, value, expected_restart) in [
        ("observability/pprof", json!({"enable": true, "addr": "127.0.0.1:8316"}), false),
        ("observability/pprof/addr", json!("127.0.0.1:9316"), false),
        ("plugins/dir", json!("custom-plugins"), false),
        ("plugins/enabled", json!(true), false),
        ("server/github-token", json!("github-secret"), false),
        ("management/allow-remote", json!(true), true),
        ("oauth/auth-dir", json!("~/selected-oauth"), true),
    ] {
        assert_eq!(patch_ok(content, path, value).1.restart_required, expected_restart, "{path}");
    }
    let unchanged = "config-version: 8\nmanagement: {allow-remote: false}\n";
    assert!(!patch_ok(unchanged, "management/allow-remote", json!(false)).1.restart_required);
}

#[test]
fn codex_switches_follow_alias_priority_in_view_and_startup_migration() {
    let template = "config-version: 8\nclient: {codex: {enable-apply-patch: true, optimize-multi-agent-v2: true}}\n";
    for field in ["enable-apply-patch", "optimize-multi-agent-v2"] {
        for (sections, expected) in [
            ("providers: {codex: {FIELD: false}}", false),
            ("providers: {codex: {FIELD: true}}\ncodex: {FIELD: false}", true),
            ("providers: {codex: {FIELD: false}}\ncodex: {FIELD: true}", false),
            ("oauth: {providers: {codex: {FIELD: false}}}\nproviders: {codex: {FIELD: true}}\ncodex: {FIELD: true}", false),
            ("client: {codex: {FIELD: true}}\noauth: {providers: {codex: {FIELD: false}}}\nproviders: {codex: {FIELD: false}}", true),
        ] {
            let content = sections.replace("FIELD", field);
            assert_eq!(view_of(&content)["client"]["codex"][field], expected, "{content}");
            let migrated = migrate_legacy_core_config_to_v8(template, &content).unwrap();
            assert_eq!(parse_yaml(&migrated)["client"]["codex"][field], expected, "{content}");
        }
    }
}

#[test]
fn codex_switch_edits_remove_stale_aliases_and_preserve_siblings() {
    for field in ["enable-apply-patch", "optimize-multi-agent-v2"] {
        for version in ["", "config-version: 8\n"] {
            let content = format!("{version}providers:\n  codex:\n    {field}: true\n    response-steering: true\ncodex:\n  {field}: false\n");
            let path = format!("client/codex/{field}");
            let (saved, _) = patch_ok(&content, &path, json!(false));
            let doc = parse_yaml(&saved);
            assert!(doc["providers"]["codex"].get(field).is_none());
            assert_eq!(doc["providers"]["codex"]["response-steering"], true);
            assert_eq!(view_of(&saved)["client"]["codex"][field], false);
            let (enabled, _) = patch_ok(&saved, &path, json!(true));
            assert_eq!(view_of(&enabled)["client"]["codex"][field], true);
        }
    }
}

#[test]
fn resetting_codex_switches_restores_default_on_in_saved_yaml() {
    for field in ["enable-apply-patch", "optimize-multi-agent-v2"] {
        for version in ["", "config-version: 8\n"] {
            let content = format!("{version}providers:\n  codex:\n    {field}: false\ncodex:\n  {field}: false\n");
            let (saved, result) = patch_rm(&content, &format!("client/codex/{field}"));
            let doc = parse_yaml(&saved);
            let section = if version.is_empty() { &doc["codex"] } else { &doc["client"]["codex"] };
            assert_eq!(section[field], true);
            assert!(doc.get("providers").is_none());
            assert_eq!(result.config["client"]["codex"][field], true);
            assert_eq!(view_of(&saved)["client"]["codex"][field], true);
        }
    }
}
