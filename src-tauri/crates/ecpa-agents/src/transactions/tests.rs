use super::*;
use serde_json::json;

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let path = crate::unique_test_temp_path(prefix);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn mkdir(&self, rel: &str) -> PathBuf {
        let p = self.0.join(rel);
        fs::create_dir_all(&p).unwrap();
        p
    }
}
impl Drop for TempDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn link_path(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = Command::new("cmd.exe").args(["/C", "mklink", "/J"]).arg(link).arg(target).creation_flags(0x08000000).output().unwrap();
        assert!(out.status.success(), "temporary junction creation failed");
    }
}

#[test]
fn codex_profile_normalization_and_model_merge_preserve_invariants() {
    let path = PathBuf::from("config.toml");
    let before = json!({
        "profile": "work", "approval_policy": "never", "sandbox_mode": "read-only",
        "profiles": {"work": {"model_provider": "third-party", "approval_policy": "on-request", "sandbox_mode": "workspace-write"}}
    });
    let mut after = before.clone();
    after.as_object_mut().unwrap().remove("profile");
    after["approval_policy"] = json!("on-request");
    after["sandbox_mode"] = json!("workspace-write");
    validate_unmanaged_preserved("codex", &[path.clone()], &path, &before, &after).unwrap();
    for key in ["approval_policy", "sandbox_mode"] {
        let mut changed = after.clone();
        changed[key] = before[key].clone();
        assert!(validate_unmanaged_preserved("codex", &[path.clone()], &path, &before, &changed).is_err());
    }

    let before = json!({"models": [{"slug": "third-party-model", "minimal_client_version": "999.0.0",
        "model_messages": {"instructions_template": "old", "retired": "old"}, "extensions": {"nested": [1, 2]}}]});
    let mut after = json!({"models": [{"slug": "third-party-model", "model_messages": {"instructions_template": "new"}}]});
    let mut expected = after.clone();
    expected["models"][0]["extensions"] = before["models"][0]["extensions"].clone();
    preserve_model_extensions("codex", Path::new(CODEX_MODEL_CATALOG_FILE), &before, &mut after);
    assert_eq!(after, expected);
}

#[test]
fn mid_transaction_external_edit_is_preserved_while_earlier_writes_are_rolled_back() {
    let home = TempDir::new("cpa-transaction-race");
    let paths = vec![home.0.join("first.json"), home.0.join("second.json")];
    for p in &paths { fs::write(p, "{}").unwrap(); }
    let (before, after) = (config_images(&paths).unwrap(), paths.iter().map(|p| (p.clone(), Some(b"{\"next\":true}".to_vec()))).collect());
    let mut writes = 0;
    let res = commit_config_transaction("pi", &paths, &before, &after, "update", None, None, &mut |client, images| {
        write_config_images(client, images)?;
        writes += 1;
        if writes == 1 { fs::write(&paths[1], "{\"external\":true}").unwrap(); }
        Ok(())
    }, true);
    assert!(res.is_err());
    assert_eq!((fs::read_to_string(&paths[0]).unwrap(), fs::read_to_string(&paths[1]).unwrap()), ("{}".into(), "{\"external\":true}".into()));
}

#[test]
fn relocated_configuration_root_accepts_writes_but_nested_links_do_not() {
    let (home, outside) = (TempDir::new("cpa-link-home"), TempDir::new("cpa-link-outside"));
    let codex_target = outside.mkdir("codex-data");
    let link = home.0.join(".codex");
    link_path(&codex_target, &link);
    let claude_dir = home.mkdir(".claude");
    let env_key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let previous = env::var_os(env_key);
    env::set_var(env_key, &home.0);
    let allowed = validate_config_path(&link.join("config.toml"));
    let canonical_home_allowed = fs::canonicalize(&home.0)
        .ok()
        .map(|canon| validate_config_path(&canon.join(".codex/config.toml")));
    let nested = link.join("nested");
    fs::create_dir_all(&nested).unwrap();
    link_path(&outside.mkdir("secret"), &nested.join("escape"));
    let rejected = validate_config_path(&nested.join("escape/config.toml"));
    link_path(&codex_target, &nested.join("self-target"));
    let rejected_self_target = validate_config_path(&nested.join("self-target/config.toml"));
    link_path(&link, &claude_dir.join("to-codex"));
    let rejected_cross_root = validate_config_path(&claude_dir.join("to-codex/config.toml"));
    link_path(&claude_dir, &nested.join("to-claude"));
    let rejected_other_root = validate_config_path(&nested.join("to-claude/settings.json"));
    let config_link = home.0.join(".config");
    link_path(&std::env::temp_dir(), &config_link);
    let rejected_temp = validate_config_path(&config_link.join("opencode/config.toml"));
    match previous { Some(v) => env::set_var(env_key, v), None => env::remove_var(env_key) }
    assert!(allowed.is_ok(), "{allowed:?}");
    if let Some(res) = canonical_home_allowed {
        assert!(res.is_ok(), "{res:?}");
    }
    assert!(rejected.is_err(), "a link inside the configuration root must stay rejected");
    assert!(
        rejected_self_target.is_err(),
        "a nested link targeting the relocated root's canonical directory must stay rejected"
    );
    assert!(
        rejected_cross_root.is_err(),
        "a nested link inside one agent root targeting another agent root must stay rejected"
    );
    assert!(
        rejected_other_root.is_err(),
        "a nested link targeting a sibling configuration root must stay rejected"
    );
    assert!(rejected_temp.is_err(), "a nested configuration link targeting the temp root must stay rejected");
}

#[test]
fn parse_reads_strict_json_and_json5_configs() {
    assert_eq!(parse_json_or_json5(r#"{"models":[{"slug":"a","n":1}]}"#).unwrap()["models"][0]["slug"], "a");
    assert_eq!(parse_json_or_json5("{\n  // comment\n  models: [{slug: 'b',},],\n}").unwrap()["models"][0]["slug"], "b");
    assert!(parse_json_or_json5("{\"models\":").is_err());
    assert!(parse(Path::new("opencode.jsonc"), Some("{\n  // keep comments working\n  \"provider\": {\"cpa-gui\": {},},\n}")).unwrap()["provider"]["cpa-gui"].is_object());
}
