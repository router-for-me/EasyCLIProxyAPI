use super::*;
use serde_json::{json, Value};

struct TestHome(PathBuf);
impl TestHome {
    fn new() -> Self {
        let path = crate::unique_test_temp_path("cpa-native-oauth");
        fs::create_dir_all(path.join(".codex")).unwrap();
        Self(path)
    }
    fn with(config: Option<&str>, auth: Option<&str>) -> Self {
        let h = Self::new();
        if let Some(c) = config { h.write("config.toml", c); }
        if let Some(a) = auth { h.write("auth.json", a); }
        h
    }
    fn path(&self, name: &str) -> PathBuf { self.0.join(".codex").join(name) }
    fn exists(&self, name: &str) -> bool { self.path(name).exists() }
    fn write(&self, name: &str, content: &str) {
        let p = self.path(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
    fn read(&self, name: &str) -> String { fs::read_to_string(self.path(name)).unwrap() }
    fn config(&self) -> toml::Value { toml::from_str(&self.read("config.toml")).unwrap() }
    fn auth_json(&self) -> Value { serde_json::from_str(&self.read("auth.json")).unwrap() }
    fn images(&self, names: &[&str]) -> Images {
        config_images(&names.iter().map(|n| self.path(n)).collect::<Vec<_>>()).unwrap()
    }
    fn apply(&self, oauth: bool) -> Result<AgentConfigActionResult, String> {
        self.apply_with(8317, "test-api-key", "cpa-alias", r#"{"models":[{"slug":"cpa-alias"}]}"#, oauth)
    }
    fn apply_with(&self, port: u16, key: &str, model: &str, catalog: &str, oauth: bool) -> Result<AgentConfigActionResult, String> {
        apply_agent_configuration_with_oauth(AgentClient::Codex, &self.0, port, key, model, AgentConfigurationOptions {
            models: &[], codex_catalog: Some(catalog), oauth_configuration: oauth,
            claude_code_model_mappings: None, claude_desktop_model_mappings: None,
        })
    }
    fn native(&self, on: bool) -> Result<AgentConfigActionResult, String> { switch_codex_native_oauth(&self.0, on) }
    fn proxy(&self, on: bool) -> Result<AgentConfigActionResult, String> { switch_codex_openai_provider(&self.0, on) }
    fn close(&self) -> Result<AgentConfigActionResult, String> { close_codex_configuration(&self.0) }
    fn native_on(&self) -> bool { codex_native_oauth_enabled(&self.0).unwrap() }
    fn proxy_on(&self) -> bool { codex_openai_proxy_enabled(&self.0).unwrap() }
    fn has_api_key(&self, key: &str) -> bool { codex_auth_file_has_api_key(&self.path("auth.json"), key) }
    fn inspected(&self) -> (bool, Option<String>, bool) {
        inspect_codex_agent_config(&self.path("config.toml"), 8317, "test-api-key").unwrap()
    }
}
impl Drop for TestHome {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

const CPA_CONFIG: &str = concat!(
    "model_provider = \"cpa-gui\"\nmodel = \"cpa-alias\"\nmodel_catalog_json = \"cpa-gui-model-catalog.json\"\n",
    "openai_base_url = \"http://localhost:8317/v1\"\nchatgpt_base_url = \"http://localhost:8317/chatgpt\"\n",
    "forced_login_method = \"api\"\nprofile = \"legacy-cpa\"\n# keep this comment\napproval_policy = \"on-request\"\n",
    "[mcp_servers.example]\ncommand = \"example\"\n",
    "[model_providers.cpa-gui]\nname = \"EasyCLIProxyAPI\"\nbase_url = \"http://127.0.0.1:8317/v1\"\n",
    "wire_api = \"responses\"\nexperimental_bearer_token = \"test-api-key\"\n",
    "[model_providers.openai]\nbase_url = \"http://localhost:8317/v1\"\n",
);
const OAUTH: &str = r#"{"auth_mode":"chatgpt","tokens":{"access_token":"test-token","refresh_token":"test-refresh"},"last_refresh":"today","custom":"keep"}"#;
const STATE_FILES: [&str; 3] = ["config.toml", "auth.json", CODEX_NATIVE_OAUTH_STATE_FILE];

fn mixed_auth() -> String { OAUTH.replace("\"auth_mode\":\"chatgpt\"", "\"auth_mode\":\"apikey\",\"OPENAI_API_KEY\":\"old-key\"") }
fn assert_missing(cfg: &toml::Value, keys: &[&str]) { for k in keys { assert!(cfg.get(*k).is_none(), "{k}"); } }
fn assert_cpa_mode(home: &TestHome, oauth: bool) {
    let auth = home.auth_json();
    assert_eq!((&auth["auth_mode"], &auth["custom"]), (&json!(if oauth { "chatgpt" } else { "apikey" }), &json!("keep")));
    if oauth { assert!(auth["tokens"]["access_token"] == "test-token" && auth.get("OPENAI_API_KEY").is_none_or(Value::is_null)); }
    else { assert!(auth["OPENAI_API_KEY"] == "test-api-key" && auth.get("tokens").is_none()); }
    let cfg = home.config();
    let p = &cfg["model_providers"]["cpa-gui"];
    assert_eq!((cfg["model_provider"].as_str(), p["base_url"].as_str(), p["experimental_bearer_token"].as_str(),
        p.get("requires_openai_auth").and_then(toml::Value::as_bool),
        p.get("supports_standalone_web_search").and_then(toml::Value::as_bool),
        p.get("env_key").is_none()),
        (Some("cpa-gui"), Some("http://127.0.0.1:8317/v1"), Some("test-api-key"), oauth.then_some(true), Some(true), true));
    assert_eq!(home.inspected(), (true, Some("cpa-alias".into()), oauth));
}

#[test]
fn api_and_oauth_share_identity_and_track_port_without_rewriting_history() {
    let home = TestHome::with(None, Some(OAUTH));
    home.write("sessions/rollout-old.jsonl", "unchanged");
    home.apply(false).unwrap();
    assert_cpa_mode(&home, false);
    assert!(!home.proxy_on());
    assert_eq!(home.config()["openai_base_url"].as_str(), Some("http://127.0.0.1:8317/v1"));
    let mut legacy = read_codex_doc(&home.0).unwrap();
    legacy["model_provider"] = toml_edit::value("openai");
    home.write("config.toml", &legacy.to_string());
    assert!(!home.inspected().0);
    home.apply(false).unwrap();
    assert_cpa_mode(&home, false);
    legacy["model_provider"] = toml_edit::value("cpa-gui");
    legacy.remove("openai_base_url");
    home.write("config.toml", &legacy.to_string());
    assert!(!home.inspected().0);
    home.apply(false).unwrap();
    assert_cpa_mode(&home, false);
    assert!(home.proxy(true).is_err());
    switch_codex_remote_compaction(&home.0, false).unwrap();
    home.apply_with(9321, "new-key", "m", r#"{"models":[{"slug":"m"}]}"#, false).unwrap();
    let active = home.config();
    assert_eq!(active["openai_base_url"].as_str(), Some("http://127.0.0.1:9321/v1"));
    assert_eq!(active["openai_base_url"], active["model_providers"]["cpa-gui"]["base_url"]);
    assert!(home.has_api_key("new-key"));
    home.native(true).unwrap();
    assert_missing(&home.config(), &["openai_base_url"]);
    home.native(false).unwrap();
    assert_eq!(home.config(), active);
    home.apply(true).unwrap();
    assert_missing(&home.config(), &["openai_base_url"]);
    assert_cpa_mode(&home, true);
    home.apply(false).unwrap();
    assert_cpa_mode(&home, false);
    home.close().unwrap();
    assert_missing(&home.config(), &["openai_base_url"]);
    assert_eq!(home.read("sessions/rollout-old.jsonl"), "unchanged");
}

#[test]
fn openai_proxy_switch_close_and_official_round_trip() {
    let home = TestHome::with(Some("openai_base_url = \"https://original.example/v1\"\n[model_providers.openai]\nbase_url = \"https://example.com/v1\"\n"), Some(OAUTH));
    home.apply(true).unwrap();
    let (before, auth) = (home.config(), home.read("auth.json"));
    home.write("sessions/untouched.jsonl", "original history");
    home.proxy(true).unwrap();
    assert!(home.proxy_on() && !home.native_on() && home.inspected().0);
    let sw = home.config();
    assert_eq!((&sw["model_providers"], &sw["openai_base_url"]), (&before["model_providers"], &before["model_providers"]["cpa-gui"]["base_url"]));
    assert_eq!((home.read("auth.json"), home.read("sessions/untouched.jsonl")), (auth, "original history".into()));
    home.proxy(true).unwrap();
    home.apply(true).unwrap();
    assert!(!home.proxy_on() && current_codex_oauth_configuration(&home.0).unwrap());
    home.proxy(false).unwrap();
    assert_eq!((&home.config()["model_providers"]["openai"], &home.config()["openai_base_url"]),
        (&before["model_providers"]["openai"], &before["openai_base_url"]));

    let h2 = TestHome::with(Some("model = \"official\"\n[model_providers.openai]\nbase_url = \"https://example.com/v1\"\n"), Some(OAUTH));
    h2.apply(true).unwrap();
    h2.proxy(true).unwrap();
    h2.close().unwrap();
    assert_eq!(h2.config()["model_providers"]["openai"]["base_url"].as_str(), Some("https://example.com/v1"));
    h2.apply(true).unwrap();
    h2.proxy(true).unwrap();
    h2.native(true).unwrap();
    assert!(!h2.proxy_on() && h2.config().get("model_providers").and_then(|p| p.get("openai")).is_none());
    h2.apply(true).unwrap();
    assert!(!h2.proxy_on());
    h2.close().unwrap();
    assert!(!h2.proxy_on() && h2.config().get("openai_base_url").is_none());
}

#[test]
fn openai_proxy_and_remote_compaction_reject_unmanaged_and_profile_configs() {
    let home = TestHome::new();
    for cfg in ["model_provider = \"openai\"\n", CPA_CONFIG] {
        home.write("config.toml", cfg);
        assert!(home.proxy(true).is_err() && home.read("config.toml") == cfg);
    }
    for cfg in ["", "invalid = [", "model_provider = \"openai\"", CPA_CONFIG] {
        home.write("config.toml", cfg);
        assert!(switch_codex_remote_compaction(&home.0, true).is_err() && home.read("config.toml") == cfg);
    }
}

#[tokio::test]
async fn openai_proxy_checks_the_credentials_the_builtin_provider_actually_sends() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (oauth, status) in [(false, 200), (true, 200), (true, 401)] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            loop {
                let mut buf = [0; 1024];
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0);
                req.extend_from_slice(&buf[..n]);
                if req.windows(4).any(|w| w == b"\r\n\r\n") { break; }
            }
            let req = String::from_utf8(req).unwrap().to_ascii_lowercase();
            assert!(req.starts_with("get /v1/models ") && req.contains(if oauth { "authorization: bearer test-token" } else { "authorization: bearer test-api-key" }));
            stream.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").as_bytes()).await.unwrap();
        });
        let config = build_codex_agent_config_with_oauth(None, &base, "test-api-key", "model", oauth).unwrap();
        let auth = if oauth { OAUTH.to_string() } else { build_codex_api_auth("test-api-key").unwrap() };
        let res = validate_codex_openai_proxy_auth(&config, &auth).await;
        if status == 200 { assert!(res.is_ok(), "{res:?}"); } else { assert_eq!(res.unwrap_err(), "CPA_CODEX_OAUTH_AUTH_UNSUPPORTED"); }
        server.await.unwrap();
    }
}

#[test]
fn native_oauth_round_trip_and_token_retention() {
    let api = build_codex_api_auth("test-api-key").unwrap();
    let home = TestHome::with(Some(CPA_CONFIG), Some(&api));
    home.write(CODEX_MODEL_CATALOG_FILE, "existing catalog");
    let original = home.config();
    home.native(true).unwrap();
    assert!(home.native_on() && !home.exists("auth.json"));
    let native = home.config();
    assert_eq!((native["model_provider"].as_str(), native["forced_login_method"].as_str()), (Some("openai"), Some("chatgpt")));
    assert_missing(&native, &["model", "model_catalog_json", "openai_base_url", "chatgpt_base_url", "profile"]);
    assert!(native["model_providers"].get("openai").is_none() && native["model_providers"]["cpa-gui"] == original["model_providers"]["cpa-gui"]);
    assert!(!sync_codex_model_catalog_if_configured(&home.0, 8317, "test-api-key", &[], "unused").unwrap());
    home.write("auth.json", OAUTH);
    home.write("config.toml", &home.read("config.toml").replace("on-request", "never"));
    home.native(false).unwrap();
    assert!(!home.native_on());
    let restored = home.config();
    for key in ROUTING_KEYS { assert_eq!(restored.get(*key), original.get(*key), "{key}"); }
    assert_eq!((&restored["model_providers"], restored["approval_policy"].as_str()), (&original["model_providers"], Some("never")));
    assert!(home.read("config.toml").contains("# keep this comment"));
    assert_eq!((home.read("auth.json"), home.read(CODEX_MODEL_CATALOG_FILE)), (api, "existing catalog".into()));
    home.native(true).unwrap();
    assert_eq!(home.read("auth.json"), OAUTH);

    let h2 = TestHome::with(Some(CPA_CONFIG), Some(OAUTH));
    h2.native(true).unwrap();
    assert_eq!(h2.read("auth.json"), OAUTH);
    let refreshed = OAUTH.replace("test-refresh", "rotated-refresh");
    h2.write("auth.json", &refreshed);
    h2.write("config.toml", &format!("model = \"native-model\"\n{}", h2.read("config.toml")));
    h2.native(false).unwrap();
    assert_eq!((h2.read("auth.json"), h2.config()["model"].as_str()), (refreshed.clone(), Some("cpa-alias")));
    h2.native(true).unwrap();
    assert_eq!((h2.config()["model"].as_str(), h2.read("auth.json")), (Some("native-model"), refreshed));
    fs::remove_file(h2.path("auth.json")).unwrap();
    h2.native(false).unwrap();
    h2.native(true).unwrap();
    assert!(!h2.exists("auth.json"), "Never resurrect credentials after the user signs out");
}

#[test]
fn native_oauth_first_login_normalization_inline_tables_catalog_and_clear() {
    let home = TestHome::new();
    assert_eq!(home.native(false).unwrap().outcome, "unchanged");
    home.native(true).unwrap();
    assert!(!home.exists("auth.json"));
    let tracked = ["config.toml", CODEX_NATIVE_OAUTH_STATE_FILE];
    let before = home.images(&tracked);
    assert_eq!(home.native(true).unwrap().outcome, "unchanged");
    assert_eq!(home.images(&tracked), before);
    home.native(false).unwrap();
    assert!(home.config().as_table().unwrap().is_empty());

    let norm: Value = serde_json::from_str(&oauth_auth(Some(&mixed_auth())).unwrap().unwrap()).unwrap();
    assert!(norm["auth_mode"] == "chatgpt" && norm["tokens"]["refresh_token"] == "test-refresh" && norm.get("OPENAI_API_KEY").is_none());

    let cl = TestHome::with(Some(CPA_CONFIG), Some(OAUTH));
    cl.native(true).unwrap();
    clear_codex_config_files(&cl.0).unwrap();
    assert!(!cl.exists(CODEX_NATIVE_OAUTH_STATE_FILE) && !cl.exists("auth.json") && !cl.native_on());

    let inl = TestHome::with(Some("model_provider = \"cpa-gui\"\nmodel_providers = { openai = { base_url = \"http://localhost:8317/v1\" }, other = { base_url = \"http://localhost:9999\" } }\n"), None);
    let orig = inl.config();
    inl.native(true).unwrap();
    assert!(inl.config()["model_providers"].get("openai").is_none() && inl.config()["model_providers"]["other"] == orig["model_providers"]["other"]);
    inl.native(false).unwrap();
    assert_eq!(inl.config(), orig);

    let cat = TestHome::with(Some(CPA_CONFIG), Some(OAUTH));
    cat.native(true).unwrap();
    assert!(cat.config().get("model_catalog_json").is_none());
    cat.write("config.toml", &format!("model_catalog_json = \"{CODEX_MODEL_CATALOG_FILE}\"\nmodel = \"native-choice\"\n{}", cat.read("config.toml")));
    cat.native(true).unwrap();
    assert!(cat.config().get("model_catalog_json").is_none() && cat.config()["model"].as_str() == Some("native-choice"));
    cat.native(false).unwrap();
    assert_eq!(cat.config()["model"].as_str(), Some("cpa-alias"));
}

#[cfg(unix)]
#[test]
fn native_oauth_credential_cache_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let home = TestHome::with(Some(CPA_CONFIG), Some(OAUTH));
    home.native(true).unwrap();
    assert_eq!(fs::metadata(home.path(CODEX_NATIVE_OAUTH_STATE_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn update_configuration_reconnects_cpa_and_restores_catalog_after_official_restore() {
    for oauth in [false, true] {
        let home = TestHome::with(Some(CPA_CONFIG), Some(OAUTH));
        home.native(true).unwrap();
        let refreshed = OAUTH.replace("test-refresh", "latest-refresh");
        home.write("auth.json", &refreshed);
        let res = home.apply_with(9321, "new-cpa-key", "new-cpa-model", r#"{"models":[{"slug":"new-cpa-model"}]}"#, oauth).unwrap();
        assert!(res.outcome == "updated" && !home.native_on());
        let cfg = home.config();
        assert_eq!((cfg["model_provider"].as_str(), cfg["model_catalog_json"].as_str(), cfg["model"].as_str(),
            cfg["model_providers"]["cpa-gui"]["base_url"].as_str(), cfg["model_providers"]["cpa-gui"]["experimental_bearer_token"].as_str(),
            cfg["forced_login_method"].as_str()),
            (Some("cpa-gui"), Some(CODEX_MODEL_CATALOG_FILE), Some("new-cpa-model"),
            Some("http://127.0.0.1:9321/v1"), Some("new-cpa-key"), Some(if oauth { "chatgpt" } else { "api" })));
        validate_codex_catalog_file(&home.path("config.toml"), "new-cpa-model").unwrap();
        if oauth { assert_eq!(home.read("auth.json"), refreshed); } else { assert!(home.has_api_key("new-cpa-key")); }
        home.native(true).unwrap();
        assert!(home.read("auth.json") == refreshed && home.config().get("model_catalog_json").is_none());
    }
}

#[test]
fn codex_cpa_switch_oauth_validation_and_provider_contract() {
    for mixed in [false, true] {
        for first in [false, true] {
            let auth = if mixed { mixed_auth() } else { OAUTH.into() };
            let home = TestHome::with(Some("forced_login_method = \"chatgpt\"\n"), Some(&auth));
            home.write("sessions/history.jsonl", "history must survive");
            for oauth in [first, first, !first, !first, first] {
                home.apply(oauth).unwrap();
                assert_cpa_mode(&home, oauth);
                let before = home.images(&STATE_FILES);
                assert!(home.apply(oauth).unwrap().outcome == "unchanged" && home.images(&STATE_FILES) == before);
            }
            assert_eq!(home.read("sessions/history.jsonl"), "history must survive");
        }
    }
    for tokens in [r#"{"account_id":"metadata-only"}"#, r#"{"access_token":" ","refresh_token":""}"#] {
        let home = TestHome::with(None, Some(&format!(r#"{{"auth_mode":"chatgpt","tokens":{tokens}}}"#)));
        let before = home.images(&STATE_FILES);
        assert!(!codex_auth_file_has_oauth_tokens(&home.path("auth.json")));
        assert!(home.apply(true).unwrap_err() == CODEX_OAUTH_LOGIN_REQUIRED_ERROR && home.images(&STATE_FILES) == before);
        home.apply(false).unwrap();
        assert!(home.has_api_key("test-api-key"));
    }
    let fresh = TestHome::new();
    fresh.apply(false).unwrap();
    assert!(fresh.has_api_key("test-api-key"));

    for first in [true, false] {
        let home = TestHome::with(Some("openai_base_url = \"https://previous.example/v1\"\n"), Some(OAUTH));
        home.apply(first).unwrap();
        if first { home.proxy(true).unwrap(); }
        assert_eq!(home.proxy_on(), first);
        home.apply(!first).unwrap();
        assert_cpa_mode(&home, !first);
        assert!(!home.proxy_on());
        let expected = if first { "http://127.0.0.1:8317/v1" } else { "https://previous.example/v1" };
        assert_eq!(home.config()["openai_base_url"].as_str(), Some(expected));
        home.apply(first).unwrap();
        assert_cpa_mode(&home, first);
        home.close().unwrap();
        assert_eq!(home.config()["openai_base_url"].as_str(), Some("https://previous.example/v1"));
    }

    let sh = TestHome::with(None, Some(OAUTH));
    sh.apply(true).unwrap();
    let applied = sh.read("config.toml");
    for prefix in ["cli_auth_credentials_store = \"auto\"\n", "forced_login_method = \"api\"\n", "profile = \"third-party\"\n"] {
        sh.write("config.toml", &format!("{prefix}{applied}"));
        assert!(!sh.inspected().0);
    }
    sh.write("config.toml", &applied);
    sh.write("auth.json", &mixed_auth());
    assert!(!sh.inspected().0);
    sh.apply(true).unwrap();
    assert_cpa_mode(&sh, true);
}

#[test]
fn codex_cpa_preserves_credentials_store_and_selected_profile_across_modes() {
    let cycle = |home: &TestHome, modes: &[bool], check: &dyn Fn(&toml::Value)| {
        for &oauth in modes {
            home.apply(oauth).unwrap();
            assert_cpa_mode(home, oauth);
            check(&home.config());
        }
    };
    for store in ["file", "keyring", "auto", "ephemeral"] {
        let orig = format!(concat!(
            "model_provider = \"third-party\"\nmodel = \"third-model\"\nprofile = \"third-party\"\n",
            "forced_login_method = \"api\"\ncli_auth_credentials_store = \"{store}\"\n",
            "openai_base_url = \"https://third.example/v1\"\n[profiles.third-party]\nmodel_provider = \"third-party\"\n",
            "[model_providers.third-party]\nbase_url = \"https://third.example/v1\"\nenv_key = \"THIRD_PARTY_API_KEY\"\n",
            "[model_providers.cpa-gui]\nenv_key = \"STALE_CPA_KEY\"\nenv_key_instructions = \"old instructions\"\n"
        ), store = store);
        let home = TestHome::with(Some(&orig), Some(OAUTH));
        let (backup, orig_cfg) = (create_backup("codex", &home.0).unwrap(), home.config());
        cycle(&home, &[true, false, true], &|cfg| {
            assert!(cfg["cli_auth_credentials_store"].as_str() == Some("file") && cfg.get("profile").is_none());
            assert_eq!((&cfg["profiles"], &cfg["model_providers"]["third-party"]), (&orig_cfg["profiles"], &orig_cfg["model_providers"]["third-party"]));
        });
        home.close().unwrap();
        let closed = home.config();
        assert_eq!((closed["cli_auth_credentials_store"].as_str(), &closed["model_provider"], &closed["profile"]),
            (Some(store), &orig_cfg["model_provider"], &orig_cfg["profile"]));
        test_restore_backup(AgentClient::Codex, &home.0, &backup.id);
        assert_eq!((home.config(), home.read("auth.json")), (orig_cfg, OAUTH.into()));
    }
    for store in ["keyring", "auto"] {
        let home = TestHome::with(Some(&format!("cli_auth_credentials_store = \"{store}\"\n{CPA_CONFIG}")), Some(OAUTH));
        cycle(&home, &[false, true, false], &|cfg| assert_eq!(cfg["cli_auth_credentials_store"].as_str(), Some("file")));
        home.close().unwrap();
        assert_eq!((home.config()["cli_auth_credentials_store"].as_str(), home.config()["profile"].as_str()), (Some(store), Some("legacy-cpa")));
    }
    for managed in [false, true] {
        let provider = if managed { MANAGED_AGENT_PROVIDER_ID } else { "third-party" };
        let orig = format!(concat!(
            "model_provider = \"{provider}\"\nmodel = \"root-model\"\nprofile = \"work\"\n",
            "approval_policy = \"never\"\nsandbox_mode = \"read-only\"\n[features]\nshell_tool = true\nmulti_agent = false\n",
            "[profiles.work]\nmodel_provider = \"third-party\"\nmodel = \"profile-model\"\n",
            "approval_policy = \"on-request\"\nsandbox_mode = \"workspace-write\"\n[profiles.work.features]\nmulti_agent = true\n",
            "[profiles.other]\napproval_policy = \"never\"\n[model_providers.third-party]\nbase_url = \"https://third.example/v1\"\nenv_key = \"THIRD_PARTY_API_KEY\"\n"
        ), provider = provider);
        let home = TestHome::with(Some(&orig), Some(OAUTH));
        let (orig_cfg, backup) = (home.config(), create_backup("codex", &home.0).unwrap());
        let sel = &orig_cfg["profiles"]["work"];
        cycle(&home, &[true, false, true], &|active| {
            assert!(active.get("profile").is_none());
            assert_eq!((&active["approval_policy"], &active["sandbox_mode"], &active["profiles"],
                active["features"]["shell_tool"].as_bool(), active["features"]["multi_agent"].as_bool()),
                (&sel["approval_policy"], &sel["sandbox_mode"], &orig_cfg["profiles"], Some(true), Some(true)));
        });
        home.close().unwrap();
        let restored = home.config();
        for key in ["profile", "approval_policy", "sandbox_mode", "features", "profiles", "model_provider", "model"] {
            assert_eq!(restored[key], orig_cfg[key], "{key}");
        }
        test_restore_backup(AgentClient::Codex, &home.0, &backup.id);
        assert_eq!((home.config(), home.read("auth.json")), (orig_cfg, OAUTH.into()));
    }
}

#[test]
fn codex_apply_close_restores_login_providers_edits_and_respects_logout() {
    let home = TestHome::with(Some("model = \"official-model\"\nforced_login_method = \"chatgpt\"\napproval_policy = \"on-request\"\n[mcp_servers.example]\ncommand = \"example\"\n"), Some(OAUTH));
    let original = home.config();
    home.apply(false).unwrap();
    assert_eq!((home.config()["model_provider"].as_str(), home.config()["forced_login_method"].as_str()), (Some("cpa-gui"), Some("api")));
    assert!(home.has_api_key("test-api-key") && validate_codex_oauth_login(&home.0).is_ok());
    let mut edited = read_codex_doc(&home.0).unwrap();
    edited["openai_base_url"] = toml_edit::value("https://example.test/edited");
    home.write("config.toml", &edited.to_string().replace("on-request", "never"));
    let mut api = home.auth_json();
    api["custom"] = json!("edited");
    home.write("auth.json", &api.to_string());
    home.apply(true).unwrap();
    home.write("auth.json", &home.read("auth.json").replace("test-refresh", "new-refresh"));
    home.apply(false).unwrap();
    home.close().unwrap();
    let res = home.config();
    assert_eq!((&res["model"], &res["forced_login_method"], &res["mcp_servers"], res["approval_policy"].as_str(),
        res["openai_base_url"].as_str(), res["model_providers"][MANAGED_AGENT_PROVIDER_ID]["base_url"].as_str()),
        (&original["model"], &original["forced_login_method"], &original["mcp_servers"], Some("never"),
        Some("https://example.test/edited"), Some("http://127.0.0.1:8317/v1")));
    assert!(res.get("model_catalog_json").is_none());
    let auth = home.auth_json();
    assert!(auth["tokens"]["refresh_token"] == "new-refresh" && auth["custom"] == "edited" && auth.get("OPENAI_API_KEY").is_none());
    assert_eq!(home.close().unwrap().outcome, "unchanged");
    home.apply(false).unwrap();
    home.native(true).unwrap();
    assert!(home.read("auth.json").contains("new-refresh"), "Official restore also uses the saved login");

    let no_rec = TestHome::with(
        Some(&build_codex_agent_config_with_oauth(Some("approval_policy = \"never\"\n"), "http://127.0.0.1:8317/v1", "test-api-key", "cpa-alias", false).unwrap()),
        Some(&build_codex_api_auth("test-api-key").unwrap()),
    );
    no_rec.close().unwrap();
    assert_missing(&no_rec.config(), &["model_provider", "model_catalog_json", "openai_base_url"]);
    assert_eq!((no_rec.config()["approval_policy"].as_str(), no_rec.config()["model_providers"][MANAGED_AGENT_PROVIDER_ID]["base_url"].as_str(), no_rec.exists("auth.json")),
        (Some("never"), Some("http://127.0.0.1:8317/v1"), false));

    let pre = TestHome::with(Some("model_provider = \"other\"\nmodel = \"other-model\"\n[model_providers.other]\nbase_url = \"https://example.test/v1\"\n"),
        Some(&build_codex_api_auth("original-key").unwrap()));
    let pre_orig = pre.config();
    pre.apply(false).unwrap();
    pre.close().unwrap();
    let pr = pre.config();
    assert_eq!((&pr["model_provider"], &pr["model"], &pr["model_providers"]["other"], pr["model_providers"][MANAGED_AGENT_PROVIDER_ID]["base_url"].as_str()),
        (&pre_orig["model_provider"], &pre_orig["model"], &pre_orig["model_providers"]["other"], Some("http://127.0.0.1:8317/v1")));
    assert!(pre.has_api_key("original-key"));

    for via_native in [false, true] {
        let lo = TestHome::with(None, Some(OAUTH));
        lo.apply(true).unwrap();
        fs::remove_file(lo.path("auth.json")).unwrap();
        if via_native { lo.native(true).unwrap(); } else {
            assert!(validate_codex_oauth_login(&lo.0).is_err());
            lo.apply(false).unwrap();
            assert!(validate_codex_oauth_login(&lo.0).is_err());
            lo.close().unwrap();
        }
        assert!(!lo.exists("auth.json"));
    }

    let rec = TestHome::with(Some(CPA_CONFIG), Some(OAUTH));
    rec.native(true).unwrap();
    rec.apply(false).unwrap();
    rec.close().unwrap();
    assert_eq!((rec.config()["model_provider"].as_str(), rec.config()["forced_login_method"].as_str(), rec.read("auth.json"), rec.native_on()),
        (Some("openai"), Some("chatgpt"), OAUTH.into(), false));
    assert_missing(&rec.config(), &["model_catalog_json", "openai_base_url", "chatgpt_base_url", "profile"]);
}

#[test]
fn codex_rejects_malformed_and_failed_updates_without_partial_writes() {
    for close_mode in [false, true] {
        for name in STATE_FILES {
            let home = if close_mode { let h = TestHome::with(None, Some(OAUTH)); h.apply(false).unwrap(); h }
                else { TestHome::with(Some(CPA_CONFIG), Some(OAUTH)) };
            home.write(name, "malformed [");
            let before = home.images(&STATE_FILES);
            assert!(if close_mode { home.close() } else { home.native(true) }.is_err() && home.images(&STATE_FILES) == before);
        }
    }
    let bad_cat = TestHome::with(Some("model = \"official-model\"\n"), Some(OAUTH));
    bad_cat.write(CODEX_MODEL_CATALOG_FILE, "malformed catalog");
    let files = ["config.toml", "auth.json", CODEX_MODEL_CATALOG_FILE, CODEX_NATIVE_OAUTH_STATE_FILE];
    let before = bad_cat.images(&files);
    assert!(bad_cat.apply(false).is_err() && bad_cat.images(&files) == before);

    let failed = TestHome::with(Some(CPA_CONFIG), Some(OAUTH));
    failed.native(true).unwrap();
    let mut paths = config_paths("codex", &failed.0).unwrap();
    paths.push(failed.path(CODEX_NATIVE_OAUTH_STATE_FILE));
    let before = config_images(&paths).unwrap();
    assert!(failed.apply_with(8317, "test-api-key", "unavailable-model", r#"{"models":[{"slug":"other-model"}]}"#, false).is_err());
    assert!(config_images(&paths).unwrap() == before && failed.native_on() && failed.config().get("model_catalog_json").is_none());
}

#[test]
fn remote_compaction_defaults_off_preserves_settings_and_survives_apply() {
    let home = TestHome::with(None, Some(OAUTH));
    home.apply(true).unwrap();
    assert!(!codex_remote_compaction_enabled(&home.0).unwrap());
    let (before, auth) = (home.config(), home.read("auth.json"));
    switch_codex_remote_compaction(&home.0, true).unwrap();
    assert!(codex_remote_compaction_enabled(&home.0).unwrap() && home.inspected().0);
    let mut expected = before.clone();
    expected["model_providers"]["cpa-gui"]["name"] = toml::Value::String("OpenAI".into());
    assert_eq!((home.config(), home.read("auth.json")), (expected, auth));
    home.apply(true).unwrap();
    assert!(codex_remote_compaction_enabled(&home.0).unwrap());
    home.proxy(true).unwrap();
    assert!(home.proxy_on() && home.inspected().0 && switch_codex_remote_compaction(&home.0, false).is_err());
    home.proxy(false).unwrap();
    switch_codex_remote_compaction(&home.0, false).unwrap();
    assert!(!codex_remote_compaction_enabled(&home.0).unwrap() && home.config() == before);
}

#[test]
fn codex_close_cleans_needs_update_remnants_and_native_oauth_state() {
    let h1 = TestHome::with(Some(&format!(
        "model_provider = \"other\"\nmodel = \"cpa-gui/gpt-5\"\nmodel_catalog_json = \"{CODEX_MODEL_CATALOG_FILE}\"\napproval_policy = \"never\"\n"
    )), Some(OAUTH));
    let paths = agent_config_paths(AgentClient::Codex, &h1.0);
    assert!(agent_has_connection_evidence(AgentClient::Codex, &paths).unwrap());
    let res = h1.close().unwrap();
    assert_eq!((res.outcome.as_str(), res.enabled, h1.config()["model_provider"].as_str(), h1.config()["approval_policy"].as_str()),
        ("updated", false, Some("other"), Some("never")));
    assert_missing(&h1.config(), &["model_catalog_json", "model"]);
    assert!(h1.read("auth.json") == OAUTH && !agent_has_connection_evidence(AgentClient::Codex, &paths).unwrap());
    assert_eq!(h1.close().unwrap().outcome, "unchanged");

    let drifted = TestHome::with(Some("model_provider = \"openai\"\nopenai_base_url = \"http://127.0.0.1:9999/v1\"\napproval_policy = \"on-request\"\n"),
        Some(&build_codex_api_auth("stale-key").unwrap()));
    assert_eq!((drifted.close().unwrap().outcome.as_str(), drifted.config()["approval_policy"].as_str()), ("updated", Some("on-request")));
    assert_missing(&drifted.config(), &["openai_base_url", "model_provider"]);

    let native = TestHome::with(Some(CPA_CONFIG), Some(OAUTH));
    native.native(true).unwrap();
    assert!(native.native_on() && native.close().unwrap().outcome == "updated" && !native.native_on());
    assert_eq!((native.config()["model_provider"].as_str(), native.config()["forced_login_method"].as_str(), native.read("auth.json")),
        (Some("openai"), Some("chatgpt"), OAUTH.into()));
}
