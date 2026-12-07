use super::*;
use serde_json::Value;

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let path = crate::unique_test_temp_path(prefix);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, rel: &str, content: &str) {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
}
impl Drop for TempDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn make_plan(client: &str, paths: Vec<PathBuf>, before: Images, after: Images, model: &str) -> TemplatePlan {
    TemplatePlan {
        client: client.into(), paths, before, after, mappings: None, mapping_revision: String::new(),
        model: model.into(), core: None, preview: TemplatePreview { revision: "reviewed".into(), files: Vec::new() },
    }
}

#[tokio::test]
async fn codex_template_uses_the_same_recoverable_auth_transaction_as_apply() {
    let home = TempDir::new("cpa-codex-template");
    let dir = home.0.join(".codex");
    home.write(".codex/auth.json", r#"{"auth_mode":"apikey","OPENAI_API_KEY":"old","tokens":{"access_token":"synthetic-access","refresh_token":"synthetic-refresh"},"custom":"keep"}"#);
    home.write(".codex/config.toml", "forced_login_method = \"api\"\ncli_auth_credentials_store = \"auto\"\n[model_providers.third]\nbase_url = \"https://third.example/v1\"\n");
    for oauth in [true, false, true, true] {
        let (before, after) = prepare_codex_cpa_configuration(
            &home.0, 8317, "synthetic-cpa-key", "synthetic-model",
            AgentConfigurationOptions {
                models: &[], codex_catalog: Some(r#"{"models":[{"slug":"synthetic-model"}]}"#),
                oauth_configuration: oauth, claude_code_model_mappings: None, claude_desktop_model_mappings: None,
            },
        ).unwrap();
        let paths = before.iter().map(|(p, _)| p.clone()).collect();
        execute_template_plan(&GuiConfigFile::default(), make_plan("codex", paths, before, after, "synthetic-model"), "reviewed").await.unwrap();
        let auth: Value = serde_json::from_slice(&fs::read(dir.join("auth.json")).unwrap()).unwrap();
        assert!(auth["auth_mode"] == if oauth { "chatgpt" } else { "apikey" } && auth["custom"] == "keep");
        assert!(inspect_codex_agent_config(&dir.join("config.toml"), 8317, "synthetic-cpa-key").unwrap().0);
        let norm: Value = serde_json::from_str(&build_codex_template_auth(&home.0).unwrap().after).unwrap();
        assert!(norm["auth_mode"] == "chatgpt" && norm["tokens"]["refresh_token"] == "synthetic-refresh");
    }
    close_codex_configuration(&home.0).unwrap();
    let restored = fs::read_to_string(dir.join("config.toml")).unwrap();
    assert!(restored.contains("\"auto\"") && restored.contains("https://third.example/v1"));
}

#[test]
fn core_failure_messages_preserve_write_causes_and_redact_secrets() {
    for (detail, expected) in [
        ("Save failed. Original configuration was restored; you can retry: Management API error (500): write_failed", "Original configuration was restored"),
        ("Save failed: Permission denied; automatic restoration failed: file is locked", "rollback also failed"),
    ] {
        let r = agent_core_error(detail.into());
        assert!(r.starts_with("Kernel alias or agent configuration write failed") && r.contains(expected) && r.ends_with(detail), "{r}");
    }
    for (detail, expected) in [
        ("YAML source: key: secret-token", None),
        ("Original configuration restored secret-token", None),
        ("Configuration changed secret-token", None),
        ("Already used by another model: claude-sonnet-5 secret-token", Some("Choose a different alias")),
        ("Unable to determine model private-model CPA configuration source; cannot create Claude Desktop alias secret-token", Some("valid access source")),
        ("Updated kernel configuration does not match the expected value (path: secret-token); write rejected", Some("format compatibility check failed")),
        ("Failed to validate updated kernel configuration: secret-token", Some("original configuration was not written")),
        ("Failed to parse kernel YAML configuration: secret-token", Some("Invalid kernel YAML configuration format")),
        ("Management API error (401): secret-token", Some("authentication failed")),
        ("Management API error (403): secret-token", Some("authentication failed")),
    ] {
        let r = agent_core_error(detail.into());
        if let Some(exp) = expected { assert!(r.contains(exp), "{r}"); }
        assert!(!r.contains("secret-token") && !r.contains("private-model"), "{r}");
    }
}

#[tokio::test]
async fn template_confirmation_and_validation_guard_file_writes() {
    let home = TempDir::new("cpa-template");
    let paths = config_paths("pi", &home.0).unwrap();
    let before = config_images(&paths).unwrap();
    let updates = build_pi_template_updates(&home.0, 8317, "secret", "model").unwrap();
    let after = prepare_config_updates("pi", &paths, &before, &updates, true).unwrap();
    let plan = || make_plan("pi", paths.clone(), before.clone(), after.clone(), "model");
    assert!(execute_template_plan(&GuiConfigFile::default(), plan(), "outdated").await.is_err() && before == config_images(&paths).unwrap());
    fs::create_dir_all(paths[0].parent().unwrap()).unwrap();
    fs::write(&paths[0], "external edit").unwrap();
    assert!(execute_template_plan(&GuiConfigFile::default(), plan(), "reviewed").await.is_err());
    assert_eq!(fs::read_to_string(&paths[0]).unwrap(), "external edit");

    let invalid = TempDir::new("cpa-template-invalid");
    let ipaths = config_paths("pi", &invalid.0).unwrap();
    let ibefore = config_images(&ipaths).unwrap();
    let mut iupd = build_pi_template_updates(&invalid.0, 8317, "secret", "model").unwrap();
    assert!(prepare_config_updates("pi", &ipaths, &ibefore, &iupd[..1], true).is_err());
    iupd[1].after = "invalid".into();
    assert!(prepare_config_updates("pi", &ipaths, &ibefore, &iupd, true).is_err() && ibefore == config_images(&ipaths).unwrap());
}
