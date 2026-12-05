use super::*;
use serde_json::json;

fn change(content: &str, path: &str, value: Json, remove: bool) -> ExtendedConfigChange {
    let document = serde_norway::from_str(content).unwrap();
    let view = extended_config_view(&document).unwrap();
    let path = parts(path);
    let current = at(&view, &path);
    ExtendedConfigChange {
        path: path.clone(),
        value,
        remove,
        expected: current.cloned().unwrap_or(Json::Null),
        expected_exists: current.is_some(),
    }
}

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
            let document = serde_norway::from_str(&restarted).unwrap();
            let view = extended_config_view(&document).unwrap();
            let actual = at(&view, &parts("multimedia/disable-image-generation"));
            assert_eq!(actual, if remove { None } else { Some(&value) });
        }
    }
    let initial = "config-version: 8\nplugins: {enabled: false}\n";
    let edits = vec![change(initial, "plugins/enabled", json!(true), false)];
    let mut config = GuiConfigFile::default();
    assert!(!record_image_generation_preference(&mut config, &edits));
    assert!(!config.image_generation_user_selected);
}

#[test]
fn extended_view_preserves_native_false_zero_empty_and_turn_secrets() {
    let document = serde_norway::from_str(
        r#"
config-version: 8
codex:
  response-steering: true
  optimize-multi-agent-v2: true
  live-media-relay:
    max-sessions: 7
    ice-servers: [{urls: ['turn:example'], username: user, credential: 'secret-value'}]
oauth:
  providers:
    codex:
      response-steering: false
      live-media-relay: {max-sessions: 0, public-ip: ''}
client: {codex: {optimize-multi-agent-v2: false}}
"#,
    )
    .unwrap();
    let view = extended_config_view(&document).unwrap();
    assert_eq!(
        view["oauth"]["providers"]["codex"]["response-steering"],
        false
    );
    assert_eq!(
        view["oauth"]["providers"]["codex"]["live-media-relay"]["max-sessions"],
        0
    );
    assert_eq!(
        view["oauth"]["providers"]["codex"]["live-media-relay"]["public-ip"],
        ""
    );
    assert_eq!(
        view["oauth"]["providers"]["codex"]["live-media-relay"]["ice-servers"][0]["credential"],
        "secret-value"
    );
    assert_eq!(view["client"]["codex"]["optimize-multi-agent-v2"], false);
    assert!(view.get("codex").is_none());
}

#[test]
fn codex_compatibility_switches_default_on_only_when_missing() {
    let document = serde_norway::from_str(
        "config-version: 8\nclient: {codex: {enable-apply-patch: false}}\n",
    )
    .unwrap();
    let view = extended_config_view(&document).unwrap();
    assert_eq!(view["client"]["codex"]["enable-apply-patch"], false);
    assert_eq!(view["client"]["codex"]["optimize-multi-agent-v2"], true);
}

#[test]
fn extended_patch_preserves_comments_provider_groups_and_credentials() {
    let content = "# keep heading\nconfig-version: 8\nserver: {host: '', port: 8317}\napi-keys: {codex: [{name: group, keys: [{api-key: upstream-secret}]}]}\noauth:\n  providers:\n    codex:\n      live-media-relay:\n        enabled: false # preserve hint\n        ice-servers: [{urls: ['turn:example'], username: user, credential: 'turn-secret'}]\n";
    let changes = [
        change(
            content,
            "oauth/providers/codex/response-steering",
            json!(true),
            false,
        ),
        change(content, "management/allow-remote", json!(true), false),
    ];
    let (rendered, result) = prepare_extended_patch(content, &changes).unwrap();
    assert!(rendered.contains("# keep heading"));
    assert!(rendered.contains("# preserve hint"));
    assert_eq!(
        result.config["api-keys"]["codex"][0]["keys"][0]["api-key"],
        "upstream-secret"
    );
    assert_eq!(
        result.config["oauth"]["providers"]["codex"]["live-media-relay"]["ice-servers"][0]
            ["credential"],
        "turn-secret"
    );
    assert!(result.restart_required);
}

#[test]
fn extended_conflicting_or_invalid_batches_are_rejected() {
    let content = "config-version: 8\nplugins: {enabled: false}\n";
    let valid = change(content, "plugins/enabled", json!(true), false);
    let invalid = change(content, "server/port", json!(2), false);
    assert!(prepare_extended_patch(content, &[valid.clone(), invalid]).is_err());
    let mut stale = valid.clone();
    stale.expected = json!(true);
    assert!(prepare_extended_patch(content, &[stale])
        .unwrap_err()
        .contains("changed externally"));
    for (path, value) in [
        ("plugins/enabled", json!({})),
        ("oauth/providers/codex/unknown", json!("x")),
        ("multimedia/disable-image-generation", json!("bad")),
        ("credentials/concurrency/max-limit", json!(-1)),
        ("oauth/model-alias/plugin-x", json!("bad")),
    ] {
        assert!(
            prepare_extended_patch(content, &[change(content, path, value, false)]).is_err(),
            "{path}"
        );
    }
    assert!(prepare_extended_patch("bad: [yaml", &[valid]).is_err());
}

#[test]
fn extended_subtrees_preserve_revisions_and_validate_new_values() {
    let content = "config-version: 8\ncredentials:\n  concurrency: {lifecycle-config-revision: 7, max-limit: 12}\n";
    let good = change(
        content,
        "credentials/concurrency",
        json!({"lifecycle-config-revision":7,"max-limit":20}),
        false,
    );
    assert_eq!(
        prepare_extended_patch(content, &[good]).unwrap().1.config["credentials"]["concurrency"]
            ["lifecycle-config-revision"],
        7
    );
    let remove = change(content, "credentials/concurrency", Json::Null, true);
    assert!(prepare_extended_patch(content, &[remove]).is_err());
    let bad = change(
        content,
        "credentials/concurrency",
        json!({"lifecycle-config-revision":8,"max-limit":20}),
        false,
    );
    assert!(prepare_extended_patch(content, &[bad]).is_err());
}

#[test]
fn extended_legacy_provider_subtree_changes_preserve_client_flags() {
    let content = "codex:\n  optimize-multi-agent-v2: true # client flag\n  response-steering: true\n  live-media-relay: {enabled: false}\nclaude-header-defaults: {user-agent: old}\n";
    let change = change(
        content,
        "oauth/providers",
        json!({"claude":{"header-defaults":{"user-agent":"new"}}}),
        false,
    );
    let (rendered, result) = prepare_extended_patch(content, &[change]).unwrap();
    let document: serde_norway::Value = serde_norway::from_str(&rendered).unwrap();
    assert_eq!(document["codex"]["optimize-multi-agent-v2"], true);
    assert!(document["codex"].get("response-steering").is_none());
    assert_eq!(document["claude-header-defaults"]["user-agent"], "new");
    assert_eq!(
        result.config["client"]["codex"]["optimize-multi-agent-v2"],
        true
    );
}

#[test]
fn extended_mixed_remove_does_not_resurrect_legacy_fallback() {
    let content = "config-version: 8\ncodex: {response-steering: true, live-media-relay: {enabled: true}}\noauth: {providers: {codex: {response-steering: false, live-media-relay: {enabled: false}}}}\n";
    let (rendered, result) = prepare_extended_patch(
        content,
        &[change(content, "oauth/providers/codex", Json::Null, true)],
    )
    .unwrap();
    assert!(at(&result.config, &parts("oauth/providers/codex")).is_none());
    assert!(!rendered.contains("response-steering"));
}

#[test]
fn extended_empty_maps_and_disjoint_external_changes_survive() {
    let original = "config-version: 8\nplugins: {configs: {example: {enabled: true}}}\n";
    let empty = change(original, "plugins/configs", json!({}), false);
    let disk = format!("{original}custom-extension: {{untouched: true}}\n");
    let (_, result) = prepare_extended_patch(&disk, &[empty]).unwrap();
    assert_eq!(result.config["plugins"]["configs"], json!({}));
    assert_eq!(result.config["custom-extension"]["untouched"], true);
}

#[test]
fn extended_dynamic_plugin_channels_and_ice_are_writable() {
    let content = "config-version: 8\n";
    let changes = [
        change(
            content,
            "oauth/model-alias/plugin-example",
            json!([{"name":"upstream","alias":"client","fork":false}]),
            false,
        ),
        change(
            content,
            "oauth/settings/meta",
            json!([{"name":"muse","max-context-length":524288}]),
            false,
        ),
        change(
            content,
            "oauth/providers/codex/live-media-relay",
            json!({"max-sessions":2,"udp-port-min":10000,"udp-port-max":10003,"ice-servers":[{"urls":["turn:example"],"username":"","credential":"secret"}]}),
            false,
        ),
    ];
    let (_, result) = prepare_extended_patch(content, &changes).unwrap();
    assert_eq!(
        result.config["oauth"]["model-alias"]["plugin-example"][0]["fork"],
        false
    );
    let bad = change(
        content,
        "oauth/providers/codex/live-media-relay",
        json!({"max-sessions":2,"udp-port-min":10000,"udp-port-max":10002}),
        false,
    );
    assert!(prepare_extended_patch(content, &[bad]).is_err());
}
#[test]
fn extended_validates_network_duration_payload_and_alias_values() {
    let content = "config-version: 8\n";
    assert!(validate_string(
        &parts("oauth/providers/codex/stream-bootstrap-timeout"),
        "15"
    ));
    assert!(validate_string(
        &parts("oauth/providers/codex/stream-bootstrap-timeout"),
        ""
    ));
    assert!(!validate_string(
        &parts("oauth/providers/codex/stream-bootstrap-timeout"),
        "999999999999999999"
    ));
    let rejected = [
        ("observability/pprof/addr", json!("bad-address")),
        (
            "oauth/providers/codex/live-media-relay/public-ip",
            json!("example.com"),
        ),
        (
            "oauth/providers/codex/live-media-relay/ice-servers",
            json!([{"urls":["https://example.com"]}]),
        ),
        ("multimedia/video-result-auth-cache-ttl", json!("tomorrow")),
        ("multimedia/gpt-image-2-base-model", json!("claude-model")),
        ("credentials/concurrency/cpa-heartbeat-timeout", json!("0s")),
        ("credentials/concurrency/busy-retry-min", json!("1.1ms")),
        (
            "credentials/concurrency/release-flush-interval",
            json!("3s"),
        ),
        ("credentials/in-flight/snapshot-interval", json!("4s")),
        ("credentials/in-flight/max-part-count", json!(1)),
        (
            "requests/payload/override-raw",
            json!([{"models":[{"name":"gpt-*"}],"params":{"x":"not-json"}}]),
        ),
        (
            "requests/payload/filter",
            json!([{"models":[{"name":"gpt-*"}],"params":{"x":true}}]),
        ),
        (
            "requests/payload/default",
            json!([{"models":[{"name":"gpt-*","headers":["bad"]}],"params":{"x":1}}]),
        ),
        (
            "oauth/model-alias/plugin-x",
            json!([{"name":"model","alias":" "}]),
        ),
        ("oauth/auth-dir", json!("")),
    ];
    for (path, value) in rejected {
        assert!(
            prepare_extended_patch(content, &[change(content, path, value, false)]).is_err(),
            "{path}"
        );
    }

    let accepted = [
        ("observability/pprof/addr", json!("[::1]:8316")),
        (
            "oauth/providers/codex/live-media-relay/public-ip",
            json!(""),
        ),
        ("multimedia/video-result-auth-cache-ttl", json!("1h30m")),
        (
            "oauth/providers/codex/stream-bootstrap-timeout",
            json!("unlimited"),
        ),
        (
            "oauth/providers/codex/stream-bootstrap-timeout",
            json!("20s"),
        ),
        (
            "requests/payload/override-raw",
            json!([{"models":[{"name":"gpt-*"}],"params":{"object":{"x":true},"number":123,"bool":false,"encoded":"{\"valid\":true}"}}]),
        ),
        (
            "requests/payload/filter",
            json!([{"models":[{"name":"gpt-*"}],"params":["tools.0"]}]),
        ),
        (
            "oauth/settings/meta",
            json!([{"name":"muse","max-context-length":0}]),
        ),
        ("oauth/auth-dir", json!("~/custom-oauth")),
        (
            "plugins/store-auth",
            json!([{"match":"https://example.com/", "type":"none", "apply-to":["metadata"]}, {"match":"https://example.org/", "apply-to":[]}]),
        ),
    ];
    for (path, value) in accepted {
        prepare_extended_patch(content, &[change(content, path, value, false)])
            .unwrap_or_else(|error| panic!("{path}: {error}"));
    }
}

#[test]
fn extended_tos_pause_window_accepts_durations_and_disable_spellings() {
    let path = parts("oauth/providers/antigravity/tos-pause-window");
    for value in ["", "0", "off", "OFF", "false", "none", "disabled", "6h", "30m", "1h30m"] {
        assert!(validate_string(&path, value), "{value}");
    }
    for value in ["-1h", "0s", "0m", "1us", "1ns", "300ms", "+1h", "2562047h"] {
        assert!(validate_string(&path, value), "{value}");
    }
    for value in [
        "abc", "6x", "6H", "6S", "1d", "15", "6h 30m", "tomorrow", "1e300s",
        "999999999999999h", "2562048h",
    ] {
        assert!(!validate_string(&path, value), "{value}");
    }
    let content = "config-version: 8\n";
    let (_, result) = prepare_extended_patch(
        content,
        &[change(content, &path.join("/"), json!("6h"), false)],
    )
    .unwrap();
    assert_eq!(result.config["oauth"]["providers"]["antigravity"]["tos-pause-window"], "6h");
    assert!(
        prepare_extended_patch(
            content,
            &[change(content, &path.join("/"), json!("abc"), false)]
        )
        .is_err()
    );
}

#[test]
fn extended_sensitive_patterns_replace_requires_ordered_pattern_rules() {
    let path = "oauth/providers/antigravity/sensitive-patterns-replace";
    let content = "config-version: 8\n";
    let rules = json!([
        {"pattern": "(?m)^RFC 2119[^\\n]*\\n?", "replacement": ""},
        {"pattern": "internal-only", "replacement": "Assistant"}
    ]);
    let (_, result) = prepare_extended_patch(content, &[change(content, path, rules, false)]).unwrap();
    let saved = result.config["oauth"]["providers"]["antigravity"]["sensitive-patterns-replace"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0]["replacement"], "");
    assert_eq!(saved[1]["replacement"], "Assistant");
    for rejected in [
        json!("not-a-list"),
        json!([{"replacement": "x"}]),
        json!([{"pattern": "   "}]),
        json!([{"pattern": "bad\u{0007}"}]),
        json!([{"pattern": "ok", "replacement": 1}]),
        json!([{"pattern": "ok", "unexpected": true}]),
    ] {
        assert!(
            prepare_extended_patch(content, &[change(content, path, rejected.clone(), false)]).is_err(),
            "{rejected}"
        );
    }
    assert!(
        prepare_extended_patch(
            content,
            &[change(
                content,
                &format!("{path}/0/pattern"),
                json!("only-pattern"),
                false
            )]
        )
        .is_err(),
        "rules are stored as whole ordered lists, not per-row leaves"
    );
}

#[test]
fn extended_session_affinity_rebind_accepts_never() {
    let content = "config-version: 8\n";
    for value in ["any", "quota", "never"] {
        prepare_extended_patch(
            content,
            &[change(
                content,
                "routing/session-affinity-rebind-on",
                json!(value),
                false,
            )],
        )
        .unwrap_or_else(|error| panic!("{value}: {error}"));
    }
    assert!(
        prepare_extended_patch(
            content,
            &[change(
                content,
                "routing/session-affinity-rebind-on",
                json!("sometimes"),
                false
            )]
        )
        .is_err()
    );
}

#[test]
fn extended_deleting_empty_native_object_removes_hidden_legacy_fallback() {
    let content = "config-version: 8\ncodex: {response-steering: true, optimize-multi-agent-v2: true}\noauth: {providers: {codex: {}}}\n";
    let (_, result) = prepare_extended_patch(
        content,
        &[change(content, "oauth/providers/codex", Json::Null, true)],
    )
    .unwrap();
    assert!(at(&result.config, &parts("oauth/providers/codex")).is_none());
    assert_eq!(
        result.config["client"]["codex"]["optimize-multi-agent-v2"],
        true
    );
}

#[test]
fn extended_auth_directory_edit_marks_restart_and_removes_legacy_value() {
    let content = "config-version: 8\nauth-dir: old\noauth: {auth-dir: current}\n";
    let (rendered, result) = prepare_extended_patch(
        content,
        &[change(
            content,
            "oauth/auth-dir",
            json!("~/selected"),
            false,
        )],
    )
    .unwrap();
    assert!(result.restart_required);
    assert_eq!(result.config["oauth"]["auth-dir"], "~/selected");
    let document: serde_norway::Value = serde_norway::from_str(&rendered).unwrap();
    assert!(document.get("auth-dir").is_none());
}

#[test]
fn extended_github_token_is_writable_in_native_and_legacy_layouts() {
    let native = "config-version: 8\nserver: {port: 8317}\n";
    let (rendered, result) = prepare_extended_patch(
        native,
        &[change(
            native,
            "server/github-token",
            json!("github-secret"),
            false,
        )],
    )
    .unwrap();
    assert_eq!(result.config["server"]["github-token"], "github-secret");
    let document: serde_norway::Value = serde_norway::from_str(&rendered).unwrap();
    assert_eq!(document["server"]["github-token"], "github-secret");
    assert_eq!(document["server"]["port"], 8317);

    let configured =
        "config-version: 8\nserver: {github-token: kept-secret}\nplugins: {enabled: false}\n";
    let (rendered, _) = prepare_extended_patch(
        configured,
        &[change(configured, "plugins/enabled", json!(true), false)],
    )
    .unwrap();
    let document: serde_norway::Value = serde_norway::from_str(&rendered).unwrap();
    assert_eq!(document["server"]["github-token"], "kept-secret");

    let legacy = "port: 8317\ngithub-token: old-secret\n";
    let view = extended_config_view(&serde_norway::from_str(legacy).unwrap()).unwrap();
    assert_eq!(view["server"]["github-token"], "old-secret");
    let (rendered, _) = prepare_extended_patch(
        legacy,
        &[change(
            legacy,
            "server/github-token",
            json!("new-secret"),
            false,
        )],
    )
    .unwrap();
    let document: serde_norway::Value = serde_norway::from_str(&rendered).unwrap();
    assert_eq!(document["github-token"], "new-secret");
    assert!(document.get("server").is_none());

    let (rendered, _) = prepare_extended_patch(
        legacy,
        &[change(legacy, "server/github-token", Json::Null, true)],
    )
    .unwrap();
    let document: serde_norway::Value = serde_norway::from_str(&rendered).unwrap();
    assert!(document.get("github-token").is_none());
}

#[test]
fn extended_restart_hint_distinguishes_live_updates_from_startup_settings() {
    let content = "config-version: 8\n";
    for (path, value) in [
        (
            "observability/pprof",
            json!({"enable": true, "addr": "127.0.0.1:8316"}),
        ),
        ("observability/pprof/addr", json!("127.0.0.1:9316")),
        ("plugins/dir", json!("custom-plugins")),
        ("plugins/enabled", json!(true)),
        ("server/github-token", json!("github-secret")),
    ] {
        let (_, result) =
            prepare_extended_patch(content, &[change(content, path, value, false)]).unwrap();
        assert!(!result.restart_required, "{path} supports live updates");
    }
    for (path, value) in [
        ("management/allow-remote", json!(true)),
        ("oauth/auth-dir", json!("~/selected-oauth")),
    ] {
        let (_, result) =
            prepare_extended_patch(content, &[change(content, path, value, false)]).unwrap();
        assert!(result.restart_required, "{path} requires a restart");
    }
    let unchanged = "config-version: 8\nmanagement: {allow-remote: false}\n";
    let (_, result) = prepare_extended_patch(
        unchanged,
        &[change(
            unchanged,
            "management/allow-remote",
            json!(false),
            false,
        )],
    )
    .unwrap();
    assert!(!result.restart_required);
}
