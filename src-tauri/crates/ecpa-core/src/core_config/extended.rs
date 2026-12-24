use super::*;
use serde_json::{Map, Value as Json};

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExtendedConfigChange {
    path: Vec<String>,
    #[serde(default)]
    value: Json,
    #[serde(default)]
    remove: bool,
    #[serde(default)]
    expected: Json,
    expected_exists: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExtendedConfigResult {
    config: Json,
    restart_required: bool,
}

const DEFAULT_ON_CODEX_SWITCHES: &[&str] = &[
    "client/codex/enable-apply-patch",
    "client/codex/optimize-multi-agent-v2",
];

// Read provider aliases before flat codex settings. Legacy writes still use PATHS.
pub(super) const CODEX_PROVIDER_ALIASES: &[(&str, &str)] = &[
    ("client/codex/enable-apply-patch", "oauth/providers/codex/enable-apply-patch"),
    ("client/codex/optimize-multi-agent-v2", "oauth/providers/codex/optimize-multi-agent-v2"),
    ("client/codex/enable-apply-patch", "providers/codex/enable-apply-patch"),
    ("client/codex/optimize-multi-agent-v2", "providers/codex/optimize-multi-agent-v2"),
];

// Longest prefixes come first. Keep legacy files in their existing layout;
// a native v8 file always reads the new spelling before a legacy fallback.
const PATHS: &[(&str, &str)] = &[
    ("client/codex/optimize-multi-agent-v2", "codex/optimize-multi-agent-v2"),
    ("client/codex/enable-apply-patch", "codex/enable-apply-patch"),
    ("oauth/providers/claude/disable-claude-cloak-mode", "disable-claude-cloak-mode"),
    ("oauth/providers/claude/claude-code", "claude-code"),
    ("oauth/providers/claude/header-defaults", "claude-header-defaults"),
    ("oauth/providers/codex/header-defaults", "codex-header-defaults"),
    ("oauth/providers/antigravity/antigravity-credits", "quota-exceeded/antigravity-credits"),
    ("oauth/providers/antigravity/signature-cache-enabled", "antigravity-signature-cache-enabled"),
    ("oauth/providers/antigravity/signature-bypass-strict", "antigravity-signature-bypass-strict"),
    ("oauth/providers/aistudio/ws-auth", "ws-auth"),
    ("oauth/providers/codex", "codex"),
    ("oauth/providers/claude", "claude"),
    ("oauth/providers/antigravity", "antigravity"),
    ("oauth/providers/devin", "devin"),
    ("oauth/providers/xai", "xai"),
    ("server/host", "host"),
    ("server/port", "port"),
    ("server/trusted-proxies", "trusted-proxies"),
    ("server/discovery", "discovery"),
    ("server/tls", "tls"),
    ("server/commercial-mode", "commercial-mode"),
    ("server/github-token", "github-token"),
    ("management", "remote-management"),
    ("credentials/concurrency", "credential-concurrency"),
    ("credentials/in-flight", "credential-in-flight"),
    ("routing/force-model-prefix", "force-model-prefix"),
    ("routing/retry/request-retry", "request-retry"),
    ("routing/retry/max-retry-credentials", "max-retry-credentials"),
    ("routing/retry/max-retry-interval", "max-retry-interval"),
    ("routing/cooldown/disable-cooling", "disable-cooling"),
    ("routing/cooldown/save-cooldown-status", "save-cooldown-status"),
    ("routing/cooldown/transient-error-cooldown-seconds", "transient-error-cooldown-seconds"),
    ("requests/proxy-url", "proxy-url"),
    ("requests/passthrough-headers", "passthrough-headers"),
    ("requests/nonstream-keepalive-interval", "nonstream-keepalive-interval"),
    ("requests/streaming", "streaming"),
    ("requests/payload", "payload"),
    ("oauth/auth-dir", "auth-dir"),
    ("oauth/auth-auto-refresh-workers", "auth-auto-refresh-workers"),
    ("oauth/model-alias", "oauth-model-alias"),
    ("oauth/settings", "oauth-settings"),
    ("oauth/excluded-models", "oauth-excluded-models"),
    ("oauth/request-scoped-errors", "oauth-request-scoped-errors"),
    ("multimedia/disable-image-generation", "disable-image-generation"),
    ("multimedia/gpt-image-2-base-model", "gpt-image-2-base-model"),
    ("multimedia/video-result-auth-cache-ttl", "video-result-auth-cache-ttl"),
    ("observability/logs/debug", "debug"),
    ("observability/logs/logging-to-file", "logging-to-file"),
    ("observability/logs/logs-max-total-size-mb", "logs-max-total-size-mb"),
    ("observability/logs/error-logs-max-files", "error-logs-max-files"),
    ("observability/logs/request-log", "request-log"),
    ("observability/usage/usage-statistics-enabled", "usage-statistics-enabled"),
    ("observability/usage/redis-usage-queue-retention-seconds", "redis-usage-queue-retention-seconds"),
    ("observability/pprof", "pprof"),
];

pub(crate) fn legacy_extended_config_paths() -> Vec<(Vec<&'static str>, Vec<&'static str>)> {
    PATHS.iter().map(|(n, l)| (l.split('/').collect(), n.split('/').collect())).collect()
}

fn parts(path: &str) -> Vec<String> {
    path.split('/').map(str::to_owned).collect()
}

fn at<'a>(value: &'a Json, path: &[String]) -> Option<&'a Json> {
    path.iter().try_fold(value, |v, k| v.as_object()?.get(k))
}

fn at_str<'a>(value: &'a Json, path: &str) -> Option<&'a Json> {
    path.split('/').try_fold(value, |v, k| v.as_object()?.get(k))
}

fn remove_path(value: &mut Json, path: &[String]) {
    let Some((key, rest)) = path.split_first() else { return; };
    let Some(obj) = value.as_object_mut() else { return; };
    if rest.is_empty() {
        obj.remove(key);
    } else if let Some(child) = obj.get_mut(key) {
        remove_path(child, rest);
        if child.as_object().is_some_and(Map::is_empty) {
            obj.remove(key);
        }
    }
}

fn set(value: &mut Json, path: &[String], next: Option<Json>) -> Result<(), String> {
    let Some(next) = next else {
        remove_path(value, path);
        return Ok(());
    };
    let (key, parents) = path.split_last().ok_or("Configuration path cannot be empty")?;
    let mut parent = value;
    for seg in parents {
        let obj = parent.as_object_mut().ok_or_else(|| format!("Configuration section {seg} must be an object"))?;
        parent = obj.entry(seg.clone()).or_insert_with(|| serde_json::json!({}));
        if parent.is_null() {
            *parent = serde_json::json!({});
        }
    }
    parent.as_object_mut().ok_or("Configuration parent must be an object")?.insert(key.clone(), next);
    Ok(())
}

fn with_fallback(current: &Json, fallback: &Json) -> Json {
    match (current.as_object(), fallback.as_object()) {
        (Some(curr), Some(fb)) if !curr.is_empty() => {
            let mut merged = fb.clone();
            for (k, v) in curr {
                merged.insert(k.clone(), fb.get(k).map_or_else(|| v.clone(), |old| with_fallback(v, old)));
            }
            Json::Object(merged)
        }
        _ => current.clone(),
    }
}

pub(crate) fn extended_config_view(document: &serde_norway::Value) -> Result<Json, String> {
    let original = serde_json::to_value(document).map_err(|e| e.to_string())?;
    if !original.is_object() {
        return Err("Kernel configuration root must be a mapping".into());
    }
    let mut config = original.clone();
    for (native, legacy) in CODEX_PROVIDER_ALIASES.iter().chain(PATHS) {
        let (native, legacy) = (parts(native), parts(legacy));
        if let Some(old) = at(&config, &legacy).cloned() {
            let value = at(&config, &native).map_or_else(|| old.clone(), |new| with_fallback(new, &old));
            set(&mut config, &legacy, None)?;
            set(&mut config, &native, Some(value))?;
        }
    }
    for path in DEFAULT_ON_CODEX_SWITCHES {
        let native = parts(path);
        if at(&config, &native).is_none() {
            set(&mut config, &native, Some(Json::Bool(true)))?;
        }
    }
    if original.get("api-keys").is_some_and(Json::is_array) {
        if at_str(&config, "access/api-keys").is_none() {
            set(&mut config, &parts("access/api-keys"), original.get("api-keys").cloned())?;
        }
        config.as_object_mut().unwrap().remove("api-keys");
    }
    for (legacy, provider) in V8_PROVIDER_FAMILIES {
        if let Some(records) = original.get(legacy) {
            let path = vec!["api-keys".into(), provider.into()];
            if at(&config, &path).is_none() {
                let records = serde_norway::to_value(records).map_err(|e| e.to_string())?;
                let groups = group_legacy_provider_records(provider, &records)?;
                set(&mut config, &path, Some(serde_json::to_value(groups).map_err(|e| e.to_string())?))?;
            }
            config.as_object_mut().unwrap().remove(legacy);
        }
    }
    Ok(config)
}

fn legacy_path(path: &[String]) -> Vec<String> {
    for (native, legacy) in PATHS {
        let prefix = parts(native);
        if path.starts_with(&prefix) {
            let mut result = parts(legacy);
            result.extend_from_slice(&path[prefix.len()..]);
            return result;
        }
    }
    path.to_vec()
}

// Only template-backed settings are writable.
const OBJECT_PATHS: &[&str] = &[
    "credentials/concurrency", "credentials/in-flight", "client/codex",
    "client/codex/web-search-result-cache", "server/response-compression", "server/discovery",
    "requests/streaming", "routing/retry", "upstream", "upstream/codex", "upstream/claude",
    "upstream/claude/header-defaults", "upstream/xai", "observability/pprof", "multimedia",
    "oauth/providers", "oauth/providers/aistudio", "oauth/providers/codex",
    "oauth/providers/codex/live-media-relay", "oauth/providers/codex/header-defaults",
    "oauth/providers/claude", "oauth/providers/claude/claude-code",
    "oauth/providers/claude/header-defaults", "oauth/providers/antigravity",
    "oauth/providers/antigravity/connection-pool", "oauth/providers/devin", "oauth/providers/xai",
];

const FIELD_GROUPS: &[(&str, &str, &str)] = &[
    ("server", "string", "github-token"),
    ("server", "uint", "max-request-body-bytes"),
    ("server", "strings", "trusted-proxies"),
    ("server/response-compression", "bool", "enabled"),
    ("server/response-compression", "uint", "min-bytes"),
    ("server/discovery", "bool", "enabled"),
    ("management", "bool", "allow-remote disable-control-panel disable-auto-update-panel"),
    ("management", "string", "base-url panel-github-repository"),
    ("credentials/concurrency", "string", "cpa-heartbeat-timeout cpa-cancel-bound reclaim-grace cleanup-interval release-flush-interval release-max-backoff busy-retry-min busy-retry-max"),
    ("credentials/concurrency", "uint", "max-limit"),
    ("credentials/in-flight", "string", "snapshot-interval stale-after staging-retention"),
    ("credentials/in-flight", "uint", "max-part-bytes max-part-count max-revision-bytes max-aggregate-groups max-details max-string-bytes"),
    ("routing", "bool", "session-affinity-subagents force-model-prefix"),
    ("routing", "rebind-on", "session-affinity-rebind-on"),
    ("routing/retry", "uint", "request-retry max-retry-credentials max-retry-interval"),
    ("routing/cooldown", "bool", "save-cooldown-status"),
    ("routing/cooldown", "int", "transient-error-cooldown-seconds"),
    ("requests", "bool", "passthrough-headers"),
    ("requests", "int", "nonstream-keepalive-interval"),
    ("requests", "uint", "tls-handshake-timeout-seconds"),
    ("requests/streaming", "int", "keepalive-seconds"),
    ("requests/streaming", "bool", "send-keepalive-before-ft"),
    ("requests/streaming", "uint", "bootstrap-retries"),
    ("client/codex", "bool", "enable-apply-patch optimize-multi-agent-v2"),
    ("client/codex/web-search-result-cache", "bool", "enabled"),
    ("client/codex/web-search-result-cache", "string", "ttl"),
    ("client/codex/web-search-result-cache", "uint", "limit"),
    ("oauth", "int", "auth-auto-refresh-workers"),
    ("oauth", "auth-dir", "auth-dir"),
    ("oauth/providers/aistudio", "bool", "ws-auth"),
    ("oauth/providers/codex", "bool", "response-steering disable-codex-cloaking stream-bootstrap-buffering orphan-delegation-compatibility model-level-cooling"),
    ("oauth/providers/codex", "string", "stream-bootstrap-timeout"),
    ("oauth/providers/codex/live-media-relay", "bool", "enabled disable-private-remote-ips"),
    ("oauth/providers/codex/live-media-relay", "string", "public-ip"),
    ("oauth/providers/codex/live-media-relay", "uint", "max-sessions"),
    ("oauth/providers/codex/live-media-relay", "port", "udp-port-min udp-port-max"),
    ("oauth/providers/codex/live-media-relay", "ice", "ice-servers"),
    ("oauth/providers/codex/header-defaults", "string", "user-agent beta-features"),
    ("oauth/providers/claude", "bool", "model-level-cooling disable-claude-cloak-mode"),
    ("oauth/providers/claude/claude-code", "bool", "disable-cloaking-model-list"),
    ("oauth/providers/claude/header-defaults", "string", "user-agent package-version runtime-version os arch timeout timezone"),
    ("oauth/providers/claude/header-defaults", "bool", "stabilize-device-profile"),
    ("oauth/providers/antigravity", "bool", "antigravity-credits signature-cache-enabled signature-bypass-strict"),
    ("oauth/providers/antigravity", "strings", "sensitive-words"),
    ("oauth/providers/antigravity", "string", "tos-pause-window"),
    ("oauth/providers/antigravity", "sensitive-patterns", "sensitive-patterns-replace"),
    ("oauth/providers/antigravity/connection-pool", "bool", "enabled"),
    ("oauth/providers/antigravity/connection-pool", "string", "idle-conn-timeout"),
    ("oauth/providers/antigravity/connection-pool", "uint", "max-idle-conns-per-host"),
    ("oauth/providers/devin", "strings", "sensitive-words"),
    ("oauth/providers/xai", "bool", "inject-x-search"),
    ("upstream/codex", "bool", "upstream-request-compression websocket-compression response-steering disable-codex-cloaking stream-bootstrap-buffering orphan-delegation-compatibility model-level-cooling"),
    ("upstream/codex", "uint", "upstream-request-compression-min-bytes"),
    ("upstream/codex", "string", "stream-bootstrap-timeout"),
    ("upstream/claude", "bool", "tool-search model-level-cooling disable-claude-cloak-mode disable-cloaking-model-list"),
    ("upstream/claude", "uint", "session-date-pin-days"),
    ("upstream/claude/header-defaults", "string", "user-agent package-version runtime-version os arch timeout timezone"),
    ("upstream/claude/header-defaults", "bool", "stabilize-device-profile"),
    ("upstream/xai", "bool", "inject-x-search"),
    ("multimedia", "image-mode", "disable-image-generation"),
    ("multimedia", "string", "gpt-image-2-base-model video-result-auth-cache-ttl"),
    ("observability/logs", "bool", "request-log"),
    ("observability/pprof", "bool", "enable"),
    ("observability/pprof", "string", "addr"),
    ("plugins", "bool", "enabled"),
    ("plugins", "string", "dir"),
    ("plugins", "strings", "store-sources"),
    ("plugins", "store-auth", "store-auth"),
];

fn field_kind(path: &[String]) -> Option<&'static str> {
    if OBJECT_PATHS.contains(&path.join("/").as_str()) { return Some("object"); }
    let (field, parent) = path.split_last()?;
    let parent = parent.join("/");
    FIELD_GROUPS.iter().find_map(|(prefix, kind, fields)| {
        (*prefix == parent && fields.split_whitespace().any(|name| name == field)).then_some(*kind)
    })
}

fn dynamic_root(path: &[String]) -> Option<&'static str> {
    ["plugins/configs", "requests/payload", "oauth/settings", "oauth/model-alias", "oauth/excluded-models", "oauth/request-scoped-errors"]
        .into_iter()
        .find(|root| path.starts_with(&parts(root)))
}

fn editable(path: &[String]) -> bool {
    !path.iter().any(|k| k.is_empty() || k.chars().any(char::is_control))
        && (field_kind(path).is_some() || dynamic_root(path).is_some())
}

fn valid_ice_url(value: &str) -> bool {
    let Some((scheme, address)) = value.split_once(':') else { return false; };
    matches!(scheme, "stun" | "stuns" | "turn" | "turns")
        && !address.is_empty()
        && !value.chars().any(char::is_whitespace)
        && reqwest::Url::parse(&format!("{scheme}://{address}"))
            .is_ok_and(|u| u.host_str().is_some() && u.path().is_empty() && u.fragment().is_none())
}

fn opt_fields_match(obj: &Map<String, Json>, fields: &[&str], pred: impl Fn(&Json) -> bool) -> bool {
    fields.iter().all(|f| obj.get(*f).is_none_or(&pred))
}
fn is_str_array(v: &Json) -> bool { v.as_array().is_some_and(|a| a.iter().all(Json::is_string)) }
fn is_obj_array(v: &Json) -> bool { v.as_array().is_some_and(|a| a.iter().all(Json::is_object)) }
fn nonempty_str_field(v: &Json, key: &str) -> bool { v.get(key).and_then(Json::as_str).is_some_and(|s| !s.trim().is_empty()) }

fn validate_payload_rule(kind: &str, rule: &Json) -> bool {
    let Some(models) = rule.get("models").and_then(Json::as_array).filter(|m| !m.is_empty()) else { return false; };
    let models_ok = models.iter().all(|m| {
        m.as_object().is_some_and(|obj| {
            nonempty_str_field(m, "name")
                && opt_fields_match(obj, &["protocol", "from-protocol"], Json::is_string)
                && opt_fields_match(obj, &["headers"], |v| v.as_object().is_some_and(|h| h.values().all(Json::is_string)))
                && opt_fields_match(obj, &["match", "not-match"], is_obj_array)
                && opt_fields_match(obj, &["exist", "not-exist"], is_str_array)
        })
    });
    if !models_ok { return false; }
    if kind == "filter" { return rule.get("params").is_some_and(is_str_array); }
    rule.get("params").and_then(Json::as_object).is_some_and(|params| {
        !kind.ends_with("-raw") || params.values().all(|v| v.as_str().is_none_or(|t| serde_json::from_str::<Json>(t).is_ok()))
    })
}

fn validate_string(path: &[String], value: &str) -> bool {
    if value.chars().any(char::is_control) { return false; }
    let key = path.join("/");
    let leaf = path.last().map(String::as_str).unwrap_or_default();
    match leaf {
        "tos-pause-window" => {
            let trimmed = value.trim();
            trimmed.is_empty()
                || matches!(trimmed.to_ascii_lowercase().as_str(), "0" | "off" | "false" | "none" | "disabled")
                || parse_go_duration_nanos(trimmed).is_some_and(|n| (n as i128).abs() < i64::MAX as i128)
        }
        "stream-bootstrap-timeout" => {
            let norm = value.trim().to_ascii_lowercase();
            matches!(norm.as_str(), "" | "0" | "none" | "unlimited" | "disabled" | "off" | "never")
                || norm.parse::<u64>().is_ok_and(|s| s <= (i64::MAX / 1_000_000_000) as u64)
                || parse_go_duration_nanos(&norm).is_some()
        }
        "cpa-heartbeat-timeout" | "cpa-cancel-bound" | "reclaim-grace" | "cleanup-interval"
        | "release-flush-interval" | "release-max-backoff" | "busy-retry-min" | "busy-retry-max"
        | "snapshot-interval" | "stale-after" | "staging-retention" | "idle-conn-timeout"
        | "video-result-auth-cache-ttl" | "ttl" => {
            parse_go_duration_nanos(value).is_some_and(|n| !path.first().is_some_and(|s| s == "credentials") || n > 0)
        }
        "public-ip" => value.is_empty() || value.parse::<IpAddr>().is_ok(),
        _ if key == "observability/pprof/addr" => {
            value.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok_and(|p| p > 0))
                && reqwest::Url::parse(&format!("http://{value}")).is_ok_and(|u| {
                    u.host_str().is_some() && u.username().is_empty() && u.password().is_none()
                        && u.path() == "/" && u.query().is_none() && u.fragment().is_none()
                })
        }
        _ if key == "multimedia/gpt-image-2-base-model" => value.is_empty() || value.to_ascii_lowercase().starts_with("gpt-"),
        _ => true,
    }
}

fn validate_dynamic_item(root: &str, channel: &str, item: &Json) -> bool {
    let Some(obj) = item.as_object() else { return false; };
    match root {
        "requests/payload" => validate_payload_rule(channel, item),
        "oauth/model-alias" | "oauth/settings" => {
            nonempty_str_field(item, "name")
                && (root != "oauth/model-alias" || nonempty_str_field(item, "alias"))
                && opt_fields_match(obj, &["fork", "force-mapping"], Json::is_boolean)
                && opt_fields_match(obj, &["max-context-length"], |v| v.as_u64().is_some())
        }
        "oauth/request-scoped-errors" => {
            item.get("status").and_then(Json::as_u64).is_some_and(|s| (100..=599).contains(&s))
                && matches!(item.get("action").and_then(Json::as_str), Some("stop" | "stop-and-cooldown" | "continue" | "continue-and-cooldown"))
                && opt_fields_match(obj, &["match", "match-regexr"], is_str_array)
        }
        _ => true,
    }
}

fn validate_value(path: &[String], value: &Json, before: &Json) -> Result<(), String> {
    if at(before, path) == Some(value) { return Ok(()); }
    let key = path.join("/");
    let err = || format!("Invalid value for {key}");
    if value.is_null() {
        return Err(format!("{key}: use remove to restore the default"));
    }
    if let Some(root) = dynamic_root(path) {
        if root == "plugins/configs" {
            return if path.len() <= 3 && !value.is_object() { Err(err()) } else { Ok(()) };
        }
        if path.len() == 2 {
            for (ch, val) in value.as_object().ok_or_else(err)? {
                let mut child = path.to_vec();
                child.push(ch.clone());
                validate_value(&child, val, before)?;
            }
            return Ok(());
        }
        if path.len() != 3
            || (root == "requests/payload" && !matches!(path[2].as_str(), "default" | "default-raw" | "override" | "override-raw" | "filter"))
        {
            return Err(err());
        }
        let items = value.as_array().ok_or_else(err)?;
        let ok = if root == "oauth/excluded-models" {
            items.iter().all(Json::is_string)
        } else {
            items.iter().all(|item| validate_dynamic_item(root, &path[2], item))
        };
        return if ok { Ok(()) } else { Err(err()) };
    }
    let valid = match field_kind(path) {
        Some("object") => {
            for (child, val) in value.as_object().ok_or_else(err)? {
                let mut next = path.to_vec();
                next.push(child.clone());
                validate_value(&next, val, before)?;
            }
            true
        }
        Some("bool") => value.is_boolean(),
        Some("rebind-on") => matches!(value.as_str(), Some("any" | "quota" | "never")),
        Some("auth-dir") => value.as_str().is_some_and(|s| !s.trim().is_empty() && s.trim() == s && !s.chars().any(char::is_control)),
        Some("string") => value.as_str().is_some_and(|s| validate_string(path, s)),
        Some("int") => value.as_i64().is_some(),
        Some("uint") => value.as_u64().is_some_and(|n| n <= i64::MAX as u64 && match key.as_str() {
            "credentials/concurrency/max-limit" => (1..=1_000_000).contains(&n),
            "credentials/in-flight/max-part-bytes" => n >= 1024,
            "credentials/in-flight/max-part-count" => (1..=64).contains(&n),
            "credentials/in-flight/max-revision-bytes" => (1..=16_777_216).contains(&n),
            "credentials/in-flight/max-aggregate-groups" => (1..=100_000).contains(&n),
            "credentials/in-flight/max-details" => n <= 10_000,
            "credentials/in-flight/max-string-bytes" => (1..=256).contains(&n),
            _ => true,
        }),
        Some("port") => value.as_u64().is_some_and(|p| p <= 65535),
        Some("strings") => value.as_array().is_some_and(|a| a.iter().all(|v| v.as_str().is_some_and(|t| !t.chars().any(char::is_control)))),
        Some("image-mode") => value.is_boolean() || matches!(value.as_str(), Some("chat" | "passthrough")),
        Some("sensitive-patterns") => value.as_array().is_some_and(|rules| rules.iter().all(|r| {
            r.as_object().is_some_and(|o| {
                o.get("pattern").and_then(Json::as_str).is_some_and(|p| !p.trim().is_empty() && !p.chars().any(char::is_control))
                    && opt_fields_match(o, &["replacement"], |v| v.as_str().is_some_and(|t| !t.chars().any(char::is_control)))
                    && o.keys().all(|k| matches!(k.as_str(), "pattern" | "replacement"))
            })
        })),
        Some("ice") => value.as_array().is_some_and(|servers| servers.iter().all(|s| {
            s.as_object().is_some_and(|o| {
                o.get("urls").and_then(Json::as_array).is_some_and(|us| !us.is_empty() && us.iter().all(|u| u.as_str().is_some_and(valid_ice_url)))
                    && opt_fields_match(o, &["username", "credential"], Json::is_string)
            })
        })),
        Some("store-auth") => value.as_array().is_some_and(|rules| rules.iter().all(|r| {
            r.as_object().is_some_and(|o| {
                o.get("match").is_some_and(Json::is_string)
                    && opt_fields_match(o, &["type"], |v| matches!(v.as_str(), Some("" | "none" | "bearer" | "basic" | "header" | "github-token")))
                    && opt_fields_match(o, &["token-env", "username-env", "password-env", "header-name", "header-value-env"], Json::is_string)
                    && opt_fields_match(o, &["allow-insecure"], Json::is_boolean)
                    && opt_fields_match(o, &["apply-to"], |v| v.as_array().is_some_and(|a| a.iter().all(|i| matches!(i.as_str(), Some("registry" | "metadata" | "artifact")))))
            })
        })),
        _ => false,
    };
    if valid { Ok(()) } else { Err(err()) }
}

fn validate_cross_field_constraints(before: &Json, native: &Json, changes: &[ExtendedConfigChange]) -> Result<(), String> {
    for path in [
        "credentials/concurrency/lifecycle-config-revision",
        "credentials/concurrency/observation-barrier-revision",
        "plugins/auth-revision",
    ] {
        if at_str(before, path) != at_str(native, path) {
            return Err(format!("Setting {path} is read-only"));
        }
    }
    let changed = |path: &str| at_str(before, path) != at_str(native, path);
    let dur = |path: &str, fallback: i64| at_str(native, path).and_then(Json::as_str).and_then(parse_go_duration_nanos).unwrap_or(fallback);
    for (min_p, max_p, d_min, d_max) in [
        ("credentials/concurrency/release-flush-interval", "credentials/concurrency/release-max-backoff", 250_000_000, 2_000_000_000),
        ("credentials/concurrency/busy-retry-min", "credentials/concurrency/busy-retry-max", 250_000_000, 1_000_000_000),
    ] {
        if changed(min_p) || changed(max_p) {
            let (min, max) = (dur(min_p, d_min), dur(max_p, d_max));
            if min > max || (min_p.ends_with("busy-retry-min") && (min % 1_000_000 != 0 || max % 1_000_000 != 0)) {
                return Err(format!("Invalid credential duration range: {min_p} / {max_p}"));
            }
        }
    }
    if (changed("credentials/in-flight/snapshot-interval") || changed("credentials/in-flight/stale-after"))
        && dur("credentials/in-flight/snapshot-interval", 2_000_000_000) > dur("credentials/in-flight/stale-after", 10_000_000_000) / 3
    {
        return Err("Credential stale-after must be at least three snapshot intervals".into());
    }
    if ["max-part-bytes", "max-part-count", "max-revision-bytes"].iter().any(|f| changed(&format!("credentials/in-flight/{f}"))) {
        let num = |f: &str, d| at_str(native, &format!("credentials/in-flight/{f}")).and_then(Json::as_u64).unwrap_or(d);
        let (part, count, rev) = (num("max-part-bytes", 262_144), num("max-part-count", 64), num("max-revision-bytes", 16_777_216));
        if part == 0 || rev < part || rev.saturating_add(part - 1) / part > count {
            return Err("Credential revision size exceeds the configured part capacity".into());
        }
    }
    if changes.iter().any(|c| c.path.starts_with(&parts("oauth/providers"))) {
        if let Some(relay) = at_str(native, "oauth/providers/codex/live-media-relay") {
            let min = relay.get("udp-port-min").and_then(Json::as_u64).unwrap_or(0);
            let max = relay.get("udp-port-max").and_then(Json::as_u64).unwrap_or(0);
            let sessions = relay.get("max-sessions").and_then(Json::as_u64).filter(|&v| v > 0).unwrap_or(32);
            if (min == 0) != (max == 0) || (min > 0 && (max < min || max - min + 1 < sessions.saturating_mul(2))) {
                return Err("The UDP port range must provide at least two ports per media session".into());
            }
        }
    }
    Ok(())
}

pub(crate) fn prepare_extended_patch(content: &str, changes: &[ExtendedConfigChange]) -> Result<(String, ExtendedConfigResult), String> {
    let original: serde_norway::Value = serde_norway::from_str(content).map_err(|e| format!("Invalid kernel YAML: {e}"))?;
    let before = extended_config_view(&original)?;
    let mut native = before.clone();
    for (index, change) in changes.iter().enumerate() {
        if !editable(&change.path) {
            return Err(format!("Setting {} is read-only", change.path.join("/")));
        }
        if changes[..index].iter().any(|o| change.path.starts_with(&o.path) || o.path.starts_with(&change.path)) {
            return Err("Configuration changes must not overlap".into());
        }
        let current = at(&before, &change.path);
        if current.is_some() != change.expected_exists || current.is_some_and(|v| *v != change.expected) {
            return Err(format!("Setting {} changed externally. Reload before saving", change.path.join("/")));
        }
        if !change.remove {
            validate_value(&change.path, &change.value, &before)?;
        }
        // Persist the same defaults used at startup so a live reload also sees them.
        let value = if change.remove {
            DEFAULT_ON_CODEX_SWITCHES.contains(&change.path.join("/").as_str()).then_some(Json::Bool(true))
        } else {
            Some(change.value.clone())
        };
        set(&mut native, &change.path, value)?;
    }
    validate_cross_field_constraints(&before, &native, changes)?;

    let v8 = core_config_uses_v8(&original);
    let mut updated = serde_json::to_value(&original).map_err(|e| e.to_string())?;
    fn write_legacy(updated: &mut Json, path: &[String], value: &Json) -> Result<(), String> {
        if let Some(obj) = value.as_object().filter(|o| !o.is_empty()) {
            for (k, v) in obj {
                let mut child = path.to_vec();
                child.push(k.clone());
                write_legacy(updated, &child, v)?;
            }
            return Ok(());
        }
        let legacy = legacy_path(path);
        let target = if value.as_object().is_some() && at(updated, &legacy).is_some() { path } else { &legacy };
        set(updated, target, Some(value.clone()))
    }
    let mappings: Vec<(Vec<String>, Vec<String>)> = PATHS
        .iter()
        .chain(CODEX_PROVIDER_ALIASES)
        .map(|(n, l)| (parts(n), parts(l)))
        .collect();
    for change in changes {
        if at(&before, &change.path) == at(&native, &change.path) { continue; }
        let mut removals = vec![change.path.clone()];
        for (canonical, legacy) in &mappings {
            if change.path.starts_with(canonical) {
                let mut target = legacy.clone();
                target.extend_from_slice(&change.path[canonical.len()..]);
                removals.push(target);
            } else if canonical.starts_with(&change.path) {
                removals.push(legacy.clone());
            }
        }
        let preserved: Vec<_> = mappings
            .iter()
            .filter(|(c, l)| !c.starts_with(&change.path) && removals.iter().any(|p| l.starts_with(p)))
            .filter_map(|(_, l)| at(&updated, l).cloned().map(|v| (l.clone(), v)))
            .collect();
        for p in removals { set(&mut updated, &p, None)?; }
        for (p, v) in preserved { set(&mut updated, &p, Some(v))?; }
        if let Some(value) = at(&native, &change.path) {
            if v8 { set(&mut updated, &change.path, Some(value.clone()))?; } else { write_legacy(&mut updated, &change.path, value)?; }
        }
    }
    let updated = serde_norway::to_value(updated).map_err(|e| e.to_string())?;
    let rendered = render_yaml_value_changes_with_deletions(content, &original, &updated)?;
    let config = extended_config_view(&updated)?;
    for change in changes {
        if at(&config, &change.path) != at(&native, &change.path) {
            return Err(format!("Cannot preserve mixed-layout configuration for {}", change.path.join("/")));
        }
    }
    let restart_required = changes.iter().any(|c| {
        at(&before, &c.path) != at(&config, &c.path)
            && ["server/host", "server/port", "server/tls", "server/trusted-proxies", "server/discovery", "management", "oauth/auth-dir"]
                .iter()
                .any(|p| c.path.starts_with(&parts(p)))
    });
    Ok((rendered, ExtendedConfigResult { config, restart_required }))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_extended_core_config() -> Result<Json, String> {
    let _guard = lock_core_config_file()?;
    let content = fs::read_to_string(core_install_dir()?.join(CORE_CONFIG_FILE))
        .map_err(|e| format!("Cannot read kernel configuration: {e}"))?;
    let document = serde_norway::from_str(&content).map_err(|e| format!("Invalid kernel YAML: {e}"))?;
    extended_config_view(&document)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_extended_core_config(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    changes: Vec<ExtendedConfigChange>,
) -> Result<ExtendedConfigResult, String> {
    let _guard = lock_core_config_file()?;
    let path = core_install_dir()?.join(CORE_CONFIG_FILE);
    let content = fs::read_to_string(&path).map_err(|e| format!("Cannot read kernel configuration: {e}"))?;
    let (updated, result) = prepare_extended_patch(&content, &changes)?;
    let mut config_guard = gui_config_state.inner.lock().map_err(|_| "GUI configuration lock is poisoned")?;
    let previous = config_guard.clone();
    let mut next = previous.clone();
    let image_pref_changed = record_image_generation_preference(&mut next, &changes);
    if updated == content && !image_pref_changed {
        return Ok(result);
    }
    let has_change = |p: &str| changes.iter().any(|c| c.path == parts(p));
    if has_change("observability/logs/request-log") {
        next.request_log = at_str(&result.config, "observability/logs/request-log").and_then(Json::as_bool).unwrap_or(false);
    }
    if has_change("plugins/enabled") {
        next.plugins_enabled = at_str(&result.config, "plugins/enabled").and_then(Json::as_bool).unwrap_or(true);
    }
    if has_change("oauth/auth-dir") {
        next.auth_dir = at_str(&result.config, "oauth/auth-dir").and_then(Json::as_str).unwrap_or("~/.cli-proxy-api").to_string();
        auth_dir_path_for_core(&next.auth_dir, &core_install_dir()?)?;
        next.auth_dir_user_selected = true;
    }
    validate_gui_config(&next)?;
    if fs::read_to_string(&path).map_err(|e| e.to_string())? != content {
        return Err("Configuration changed externally. Reload before saving".into());
    }
    let gui_changed = image_pref_changed
        || next.request_log != previous.request_log
        || next.plugins_enabled != previous.plugins_enabled
        || next.auth_dir != previous.auth_dir
        || next.auth_dir_user_selected != previous.auth_dir_user_selected;
    if let Err(error) = write_core_config_if_changed(&path, &updated).and_then(|_| if gui_changed { write_gui_config(&next) } else { Ok(()) }) {
        let rollback = write_core_config_if_changed(&path, &content).err();
        return Err(config_update_error_with_rollback(error, rollback));
    }
    *config_guard = next;
    Ok(result)
}

fn record_image_generation_preference(config: &mut GuiConfigFile, changes: &[ExtendedConfigChange]) -> bool {
    if config.image_generation_user_selected || !changes.iter().any(|c| c.path == parts("multimedia/disable-image-generation")) {
        return false;
    }
    config.image_generation_user_selected = true;
    true
}

#[cfg(test)]
mod tests;
