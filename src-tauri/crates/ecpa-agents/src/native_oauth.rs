use super::*;
use serde_json::Value;
use toml_edit::{DocumentMut, Item, TableLike};

#[cfg(test)]
mod tests;

pub(crate) const CODEX_NATIVE_OAUTH_STATE_FILE: &str = "cpa-native-oauth.json";

const ROUTING_KEYS: &[&str] = &[
    "model_provider", "model", "model_catalog_json", "openai_base_url",
    "chatgpt_base_url", "forced_login_method", "profile", "cli_auth_credentials_store",
];

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct NativeOAuthState {
    version: u32,
    enabled: bool,
    cpa_settings: String,
    cpa_auth: Option<String>,
    native_auth: Option<String>,
    native_model: Option<String>,
    original_settings: Option<String>,
    original_auth: Option<String>,
    restore_full_routing: bool,
    original_openai_override: Option<String>,
}

fn toml_str<'a>(table: &'a dyn TableLike, key: &str) -> Option<&'a str> {
    table.get(key).and_then(Item::as_str)
}

fn read_codex_doc(home: &Path) -> Result<DocumentMut, String> {
    let content = read_optional_text(&codex_configuration_directory(home).join("config.toml"))?;
    parse_codex_document(content.as_deref(), "Codex config.toml")
}

fn codex_switch_paths(home: &Path) -> Vec<PathBuf> {
    let dir = codex_configuration_directory(home);
    vec![dir.join(CODEX_NATIVE_OAUTH_STATE_FILE), dir.join("auth.json"), dir.join("config.toml")]
}

fn encode_state(state: &NativeOAuthState, err: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec_pretty(state).map_err(|_| err.to_string())
}

fn parse_state(bytes: Option<&[u8]>) -> Result<NativeOAuthState, String> {
    let Some(bytes) = bytes else { return Ok(NativeOAuthState { version: 1, ..Default::default() }); };
    let state: NativeOAuthState = serde_json::from_slice(bytes)
        .map_err(|_| "Unable to read Codex access mode switch record. Check the configuration file")?;
    if state.version != 1 { return Err("Unsupported Codex access mode switch record version".into()); }
    Ok(state)
}

fn native_selected(doc: &DocumentMut, state: &NativeOAuthState) -> bool {
    state.enabled && toml_str(doc.as_table(), "model_provider") == Some("openai") && toml_str(doc.as_table(), "forced_login_method") == Some("chatgpt")
}

fn restore_keys<'a>(target: &mut DocumentMut, source: &DocumentMut, keys: impl IntoIterator<Item = &'a str>) {
    for key in keys { restore_codex_table_item(target.as_table_mut(), Some(source.as_table()), key); }
}

fn remove_openai_override(doc: &mut DocumentMut) {
    if let Some(p) = doc.get_mut("model_providers").and_then(Item::as_table_like_mut) {
        p.remove("openai");
        if p.is_empty() { doc.remove("model_providers"); }
    }
}

fn copy_openai_override(target: &mut DocumentMut, source: &DocumentMut) {
    if let Some(openai) = source.get("model_providers").and_then(Item::as_table_like).and_then(|t| t.get("openai")) {
        ensure_toml_child_table(target.as_table_mut(), "model_providers").insert("openai", openai.clone());
    }
}

fn clear_cpa_state(state: &mut NativeOAuthState) {
    state.enabled = false;
    state.original_settings = None;
    state.original_auth = None;
    state.restore_full_routing = false;
    state.cpa_settings.clear();
    state.cpa_auth = None;
}

fn check_managed_provider<'a>(doc: &'a DocumentMut, err: &str) -> Result<&'a dyn TableLike, String> {
    let p = codex_provider_table(doc).ok_or("Missing CPA provider configuration")?;
    if !toml_str(p, "name").is_some_and(is_codex_managed_provider_name) || !toml_str(p, "base_url").is_some_and(is_managed_agent_base_url) {
        return Err(err.into());
    }
    Ok(p)
}

fn commit_codex_toml(
    home: &Path, action: &str, mutate: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<AgentConfigActionResult, String> {
    let paths = vec![codex_configuration_directory(home).join("config.toml")];
    let before = config_images(&paths)?;
    let mut doc = parse_codex_document(text(before[0].1.as_deref())?, "Codex config.toml")?;
    mutate(&mut doc)?;
    let after = vec![(paths[0].clone(), Some(doc.to_string().into_bytes()))];
    commit_config("codex", &paths, &before, &after, action, None)
}

fn commit_prepared_codex(
    before: &Images, after: &Images, action: &str, model: Option<String>,
) -> Result<AgentConfigActionResult, String> {
    let paths: Vec<_> = before.iter().map(|(p, _)| p.clone()).collect();
    commit_config("codex", &paths, before, after, action, model)
}

fn has_cpa_openai_route(doc: &DocumentMut) -> bool {
    codex_provider_table(doc).is_some_and(|p| {
        toml_str(p, "name").is_some_and(is_codex_managed_provider_name)
            && toml_str(doc.as_table(), "openai_base_url").is_some_and(|b| toml_str(p, "base_url") == Some(b))
    })
}

// The history route alone does not select the built-in provider for new threads.
pub fn codex_uses_openai_proxy(doc: &DocumentMut) -> bool {
    toml_str(doc.as_table(), "model_provider") == Some("openai") && has_cpa_openai_route(doc)
}

fn uses_api_history_route(doc: &DocumentMut) -> bool {
    toml_str(doc.as_table(), "model_provider") == Some(MANAGED_AGENT_PROVIDER_ID)
        && has_cpa_openai_route(doc)
        && codex_provider_table(doc).and_then(|p| p.get("requires_openai_auth")).and_then(Item::as_bool) != Some(true)
}

pub(crate) fn codex_openai_proxy_enabled(home: &Path) -> Result<bool, String> {
    Ok(codex_uses_openai_proxy(&read_codex_doc(home)?))
}

// A user may edit or remove the endpoint after applying the configuration.
// Keep the original login snapshot, but don't undo that edit on close.
fn recorded_openai_identity(doc: &DocumentMut, state: &NativeOAuthState) -> bool {
    !native_selected(doc, state) && state.original_openai_override.is_some()
        && toml_str(doc.as_table(), "model_provider") == Some("openai")
        && toml_str(doc.as_table(), "model_catalog_json") == Some(CODEX_MODEL_CATALOG_FILE)
        && codex_provider_table(doc).is_some_and(|p| toml_str(p, "name").is_some_and(is_codex_managed_provider_name))
}

fn restore_cpa_provider_identity(doc: &mut DocumentMut, state: &mut NativeOAuthState) -> Result<(), String> {
    let drifted = toml_str(doc.as_table(), "model_provider") == Some("openai") && toml_str(doc.as_table(), "openai_base_url").is_some_and(is_managed_agent_base_url);
    if codex_uses_openai_proxy(doc) || uses_api_history_route(doc) || drifted {
        let saved = parse_codex_document(state.original_openai_override.as_deref(), "Saved OpenAI provider")?;
        restore_codex_table_item(doc.as_table_mut(), Some(saved.as_table()), "openai_base_url");
    } else if !recorded_openai_identity(doc, state) {
        if toml_str(doc.as_table(), "model_provider") == Some(MANAGED_AGENT_PROVIDER_ID) {
            state.original_openai_override = None;
        }
        return Ok(());
    }
    doc["model_provider"] = toml_edit::value(MANAGED_AGENT_PROVIDER_ID);
    state.original_openai_override = None;
    Ok(())
}

pub(crate) fn restore_codex_proxy_identity_for_removal(doc: &mut DocumentMut, config_path: &Path) -> Result<(), String> {
    if toml_str(doc.as_table(), "model_provider") != Some("openai") && !uses_api_history_route(doc) { return Ok(()); }
    let mut state = parse_state(read_agent_bytes(&config_path.with_file_name(CODEX_NATIVE_OAUTH_STATE_FILE))?.as_deref())?;
    if !has_cpa_openai_route(doc) && !recorded_openai_identity(doc, &state) { return Ok(()); }
    restore_cpa_provider_identity(doc, &mut state)
}

pub(crate) fn switch_codex_openai_provider(home: &Path, enabled: bool) -> Result<AgentConfigActionResult, String> {
    let dir = codex_configuration_directory(home);
    let paths = vec![dir.join(CODEX_NATIVE_OAUTH_STATE_FILE), dir.join("config.toml")];
    let before = config_images(&paths)?;
    let mut state = parse_state(before[0].1.as_deref())?;
    let mut doc = parse_codex_document(text(before[1].1.as_deref())?, "Codex config.toml")?;
    let currently = codex_uses_openai_proxy(&doc);
    if native_selected(&doc, &state) || (!currently && toml_str(doc.as_table(), "model_provider") != Some(MANAGED_AGENT_PROVIDER_ID)) {
        return Err("Apply the CPA configuration before changing the provider identity".into());
    }
    if toml_str(doc.as_table(), "profile").is_some_and(|p| !p.trim().is_empty()) {
        return Err("An active Codex profile can override the provider. Remove the profile selection before switching".into());
    }
    if enabled != currently && codex_provider_table(&doc).and_then(|p| p.get("requires_openai_auth")).and_then(Item::as_bool) != Some(true) {
        return Err("Apply the Codex API key configuration to use the cpa-gui provider identity".into());
    }
    if enabled != currently {
        if enabled {
            let base_url = check_managed_provider(&doc, "Apply the CPA configuration before changing the provider identity")?
                .get("base_url").cloned().ok_or("Missing CPA endpoint")?;
            let mut saved = DocumentMut::new();
            restore_codex_table_item(saved.as_table_mut(), Some(doc.as_table()), "openai_base_url");
            state.original_openai_override = Some(saved.to_string());
            doc["openai_base_url"] = base_url;
            doc["model_provider"] = toml_edit::value("openai");
        } else {
            restore_cpa_provider_identity(&mut doc, &mut state)?;
        }
    }
    let after = vec![
        (paths[0].clone(), Some(encode_state(&state, "Failed to save provider switch record")?)),
        (paths[1].clone(), Some(doc.to_string().into_bytes())),
    ];
    commit_config("codex", &paths, &before, &after, "provider-identity", None)
}

// Validate the credentials the built-in provider will send against CPA before switching.
async fn validate_codex_openai_proxy_auth(config: &str, auth: &str) -> Result<(), String> {
    let doc = parse_codex_document(Some(config), "Codex config.toml")?;
    let provider = codex_provider_table(&doc).ok_or("Missing CPA provider configuration")?;
    let base = toml_str(provider, "base_url").ok_or("Missing CPA endpoint")?;
    if !is_managed_agent_base_url(base) {
        return Err("Apply the CPA configuration before changing the provider identity".into());
    }
    let auth = parse_agent_json_object(Some(auth), "Codex auth.json")?;
    let oauth = provider.get("requires_openai_auth").and_then(Item::as_bool) == Some(true);
    let token = if oauth { auth.get("tokens").and_then(|t| t.get("access_token")) } else { auth.get("OPENAI_API_KEY") }
        .and_then(Value::as_str).filter(|t| !t.trim().is_empty()).ok_or("Missing Codex credentials")?;
    let tls = base.starts_with("https://") && managed_core_tls_enabled();
    let client = ecpa_core::shared_http_client("", tls, false).map_err(|_| "Failed to create CPA authentication check")?;
    let mut req = client.get(format!("{}/models", base.trim_end_matches('/'))).timeout(Duration::from_secs(10)).bearer_auth(token);
    if oauth {
        if let Some(account) = auth.get("tokens").and_then(|t| t.get("account_id")).and_then(Value::as_str) {
            req = req.header("ChatGPT-Account-ID", account);
        }
    }
    let status = req.send().await.map_err(|_| "Unable to check CPA authentication. Ensure the core is running")?.status();
    if status.is_success() { return Ok(()); }
    if oauth && matches!(status.as_u16(), 401 | 403) { return Err("CPA_CODEX_OAUTH_AUTH_UNSUPPORTED".into()); }
    Err(format!("CPA authentication check failed (HTTP {})", status.as_u16()))
}

pub(crate) fn codex_native_oauth_state_enabled(codex_dir: &Path) -> Result<bool, String> {
    Ok(parse_state(read_agent_bytes(&codex_dir.join(CODEX_NATIVE_OAUTH_STATE_FILE))?.as_deref())?.enabled)
}

pub(crate) fn codex_flags_from_value(root: &Value, native_state_enabled: bool) -> (bool, bool, bool) {
    let provider = root.pointer(&format!("/model_providers/{MANAGED_AGENT_PROVIDER_ID}")).and_then(Value::as_object);
    let mp = root.get("model_provider").and_then(Value::as_str);
    let native_oauth = native_state_enabled && mp == Some("openai") && root.get("forced_login_method").and_then(Value::as_str) == Some("chatgpt");
    let openai_proxy = mp == Some("openai") && provider.is_some_and(|p| {
        p.get("name").and_then(Value::as_str).is_some_and(is_codex_managed_provider_name)
            && root.get("openai_base_url").and_then(Value::as_str).is_some_and(|b| p.get("base_url").and_then(Value::as_str) == Some(b))
    });
    let remote_compaction = provider.and_then(|p| p.get("name")).and_then(Value::as_str) == Some("OpenAI");
    (native_oauth, openai_proxy, remote_compaction)
}

pub(crate) fn codex_native_oauth_enabled(home: &Path) -> Result<bool, String> {
    let dir = codex_configuration_directory(home);
    let state = parse_state(read_agent_bytes(&dir.join(CODEX_NATIVE_OAUTH_STATE_FILE))?.as_deref())?;
    Ok(state.enabled && native_selected(&read_codex_doc(home)?, &state))
}

fn routing_settings(doc: &DocumentMut) -> DocumentMut {
    let mut saved = DocumentMut::new();
    restore_keys(&mut saved, doc, ROUTING_KEYS.iter().copied());
    if let Some(settings) = codex_selected_profile_settings(doc) {
        restore_keys(&mut saved, doc, settings.iter().map(|(k, _)| k));
        if let Some(name) = toml_str(doc.as_table(), "profile") {
            ensure_toml_child_table(saved.as_table_mut(), "profiles").insert(name, doc["profiles"][name].clone());
        }
    }
    copy_openai_override(&mut saved, doc);
    saved
}

pub(crate) fn codex_has_oauth_tokens(tokens: Option<&Value>) -> bool {
    tokens.and_then(Value::as_object).is_some_and(|t| {
        ["access_token", "refresh_token"].iter().any(|k| t.get(*k).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()))
    })
}

fn oauth_auth(content: Option<&str>) -> Result<Option<String>, String> {
    let Some(content) = content else { return Ok(None); };
    let mut root = parse_agent_json_object(Some(content), "Codex auth.json")?;
    if !codex_has_oauth_tokens(root.get("tokens")) { return Ok(None); }
    if root.get("auth_mode").and_then(Value::as_str) == Some("chatgpt") && root.get("OPENAI_API_KEY").is_none_or(Value::is_null) {
        return Ok(Some(content.to_string()));
    }
    root.remove("OPENAI_API_KEY");
    root.insert("auth_mode".into(), serde_json::json!("chatgpt"));
    Ok(Some(render_agent_json(root, "Codex auth.json")?))
}

fn auth_uses_api_key(content: Option<&str>) -> Result<bool, String> {
    let root = parse_agent_json_object(content, "Codex auth.json")?;
    Ok(root.get("auth_mode").and_then(Value::as_str) == Some("apikey")
        || root.get("OPENAI_API_KEY").and_then(Value::as_str).is_some_and(|k| !k.trim().is_empty()))
}

fn resolve_oauth_auth(auth: Option<&str>, allow_saved: bool, state: &NativeOAuthState) -> Result<Option<String>, String> {
    match oauth_auth(auth)? {
        Some(current) => Ok(Some(current)),
        None if allow_saved && auth_uses_api_key(auth)? => oauth_auth(state.native_auth.as_deref()),
        None => Ok(None),
    }
}

fn merge_codex_auth(current: Option<&str>, source: Option<&str>) -> Result<Option<String>, String> {
    let mut root = parse_agent_json_object(current, "Codex auth.json")?;
    let original = root.clone();
    let source_map = parse_agent_json_object(source, "Codex saved auth.json")?;
    for key in ["auth_mode", "OPENAI_API_KEY", "tokens", "last_refresh"] {
        root.remove(key);
        if let Some(value) = source_map.get(key) { root.insert(key.into(), value.clone()); }
    }
    if root.is_empty() { return Ok(None); }
    if root == original { return Ok(current.map(str::to_string)); }
    if root == source_map { return Ok(source.map(str::to_string)); }
    Ok(Some(render_agent_json(root, "Codex auth.json")?))
}

pub(crate) fn available_codex_oauth_auth(home: &Path) -> Result<String, String> {
    let dir = codex_configuration_directory(home);
    let current = read_optional_text(&dir.join("auth.json"))?;
    if let Some(auth) = oauth_auth(current.as_deref())? { return Ok(auth); }
    if auth_uses_api_key(current.as_deref())? {
        let state = parse_state(read_agent_bytes(&dir.join(CODEX_NATIVE_OAUTH_STATE_FILE))?.as_deref())?;
        if let Some(auth) = oauth_auth(state.native_auth.as_deref())? {
            return merge_codex_auth(current.as_deref(), Some(&auth))?.ok_or_else(|| CODEX_OAUTH_LOGIN_REQUIRED_ERROR.into());
        }
    }
    Err(CODEX_OAUTH_LOGIN_REQUIRED_ERROR.into())
}

pub fn close_codex_configuration(home: &Path) -> Result<AgentConfigActionResult, String> {
    let paths = codex_switch_paths(home);
    let before = config_images(&paths)?;
    let mut state = parse_state(before[0].1.as_deref())?;
    let mut current = parse_codex_document(text(before[2].1.as_deref())?, "Codex config.toml")?;
    restore_cpa_provider_identity(&mut current, &mut state)?;
    let has_provider = toml_str(current.as_table(), "model_provider") == Some(MANAGED_AGENT_PROVIDER_ID);
    let has_catalog = toml_str(current.as_table(), "model_catalog_json") == Some(CODEX_MODEL_CATALOG_FILE);
    let has_model = toml_str(current.as_table(), "model").is_some_and(|m| m == MANAGED_AGENT_PROVIDER_ID || m.starts_with(&format!("{MANAGED_AGENT_PROVIDER_ID}/")));
    let (next_state, next_auth, rendered) = if !has_provider {
        if !has_catalog && !has_model && !state.enabled {
            return Ok(action_result("unchanged", false, None, Vec::new(), Vec::new()));
        }
        if let Some(auth) = text(before[1].1.as_deref())? { parse_agent_json_object(Some(auth), "Codex auth.json")?; }
        if has_catalog { current.remove("model_catalog_json"); }
        if has_model { current.remove("model"); }
        clear_cpa_state(&mut state);
        state.original_openai_override = None;
        let ns = before[0].1.as_ref().map(|_| encode_state(&state, "Failed to save Codex switch record")).transpose()?;
        (ns, before[1].1.clone(), current.to_string())
    } else {
        let original = state.original_settings.as_deref();
        let restored = build_restored_codex_agent_config(Some(&current.to_string()), original)?;
        let mut doc = parse_codex_document(restored.as_deref(), "Codex restored config.toml")?;
        if let Some(original) = original {
            let saved = parse_codex_document(Some(original), "Codex saved settings")?;
            let keys: &[&str] = if state.restore_full_routing { ROUTING_KEYS } else { &["forced_login_method", "profile", "cli_auth_credentials_store"] };
            restore_keys(&mut doc, &saved, keys.iter().copied());
            if state.restore_full_routing {
                remove_openai_override(&mut doc);
                copy_openai_override(&mut doc, &saved);
            }
        } else {
            doc.remove("forced_login_method");
        }
        let auth = text(before[1].1.as_deref())?;
        let next_auth = if auth_uses_api_key(state.original_auth.as_deref())? {
            merge_codex_auth(auth, state.original_auth.as_deref())?
        } else {
            merge_codex_auth(auth, resolve_oauth_auth(auth, true, &state)?.as_deref())?
        };
        state.native_auth = oauth_auth(next_auth.as_deref())?;
        clear_cpa_state(&mut state);
        (Some(encode_state(&state, "Failed to save Codex switch record")?), next_auth.map(String::into_bytes), doc.to_string())
    };
    let after = vec![
        (paths[0].clone(), next_state),
        (paths[1].clone(), next_auth),
        (paths[2].clone(), (!rendered.trim().is_empty()).then(|| rendered.into_bytes())),
    ];
    let mut result = commit_config("codex", &paths, &before, &after, "close", None)?;
    result.enabled = false;
    Ok(result)
}

fn prepare_native_oauth_switch(home: &Path, enabled: bool) -> Result<(Images, Images), String> {
    let paths = codex_switch_paths(home);
    let before = config_images(&paths)?;
    let mut state = parse_state(before[0].1.as_deref())?;
    let auth = text(before[1].1.as_deref())?;
    if let Some(auth) = auth { parse_agent_json_object(Some(auth), "Codex auth.json")?; }
    let mut doc = parse_codex_document(text(before[2].1.as_deref())?, "Codex config.toml")?;
    let currently_native = native_selected(&doc, &state);
    if !enabled && !currently_native { return Ok((before.clone(), before)); }
    let next_auth = if enabled {
        if currently_native {
            state.native_model = toml_str(doc.as_table(), "model").map(str::to_string);
        } else {
            state.cpa_settings = routing_settings(&doc).to_string();
            state.cpa_auth = auth.map(str::to_string);
        }
        let next = resolve_oauth_auth(auth, !currently_native, &state)?;
        for key in ROUTING_KEYS { doc.remove(key); }
        remove_openai_override(&mut doc);
        doc["model_provider"] = toml_edit::value("openai");
        doc["forced_login_method"] = toml_edit::value("chatgpt");
        if let Some(model) = state.native_model.as_deref() { doc["model"] = toml_edit::value(model); }
        next
    } else {
        state.native_auth = oauth_auth(auth)?;
        state.native_model = toml_str(doc.as_table(), "model").map(str::to_string);
        let saved = parse_codex_document(Some(&state.cpa_settings), "Codex CPA access configuration")?;
        restore_keys(&mut doc, &saved, ROUTING_KEYS.iter().copied());
        remove_openai_override(&mut doc);
        if let Some(openai) = saved.get("model_providers").and_then(Item::as_table_like).and_then(|p| p.get("openai")) {
            if !doc.contains_key("model_providers") { doc["model_providers"] = Item::Table(toml_edit::Table::new()); }
            doc["model_providers"].as_table_like_mut().ok_or("Invalid Codex model_providers format")?.insert("openai", openai.clone());
        }
        if oauth_auth(state.cpa_auth.as_deref())?.is_some() { state.native_auth.clone() } else { state.cpa_auth.clone() }
    };
    state.enabled = enabled;
    let rendered = doc.to_string();
    parse_codex_document(Some(&rendered), "Codex config.toml")?;
    let after = vec![
        (paths[0].clone(), Some(encode_state(&state, "Failed to save Codex access mode switch record")?)),
        (paths[1].clone(), next_auth.map(String::into_bytes)),
        (paths[2].clone(), Some(rendered.into_bytes())),
    ];
    Ok((before, after))
}

pub(crate) fn switch_codex_native_oauth(home: &Path, enabled: bool) -> Result<AgentConfigActionResult, String> {
    let (before, after) = prepare_native_oauth_switch(home, enabled)?;
    commit_prepared_codex(&before, &after, "native-oauth", None)
}

pub(crate) fn apply_codex_cpa_configuration(
    home: &Path, port: u16, api_key: &str, model: &str, options: AgentConfigurationOptions<'_>,
) -> Result<AgentConfigActionResult, String> {
    let (before, after) = prepare_codex_cpa_configuration(home, port, api_key, model, options)?;
    commit_prepared_codex(&before, &after, "update", Some(model.to_string()))
}

pub(crate) fn prepare_codex_cpa_configuration(
    home: &Path, port: u16, api_key: &str, model: &str, options: AgentConfigurationOptions<'_>,
) -> Result<(Images, Images), String> {
    let (native_before, mut native_after) = prepare_native_oauth_switch(home, false)?;
    let mut state = parse_state(native_after[0].1.as_deref())?;
    let current_doc = parse_codex_document(text(native_before[2].1.as_deref())?, "Codex config.toml")?;
    let auth = text(native_before[1].1.as_deref())?;
    if !codex_uses_openai_proxy(&current_doc) && !recorded_openai_identity(&current_doc, &state)
        && toml_str(current_doc.as_table(), "model_provider") != Some(MANAGED_AGENT_PROVIDER_ID) {
        state.restore_full_routing = native_selected(&current_doc, &parse_state(native_before[0].1.as_deref())?);
        state.original_settings = Some(routing_settings(&current_doc).to_string());
        state.original_auth = auth.map(str::to_string);
    } else if state.original_settings.is_none() {
        let mut saved = if codex_selected_profile_settings(&current_doc).is_some() { routing_settings(&current_doc) } else { DocumentMut::new() };
        restore_keys(&mut saved, &current_doc, ["profile", "cli_auth_credentials_store"]);
        if !saved.as_table().is_empty() { state.original_settings = Some(saved.to_string()); }
    }
    if let Some(auth) = oauth_auth(auth)? { state.native_auth = Some(auth); } else if !auth_uses_api_key(auth)? { state.native_auth = None; }

    let config_paths = config_paths("codex", home)?;
    let current = config_images(&config_paths)?;
    if current.iter().any(|img| native_before.iter().any(|(p, b)| p == &img.0 && b != &img.1)) {
        return Err("Configuration was modified by another program. Refresh and try again".into());
    }
    let mut restored_config = native_after[2].clone();
    let mut restored_doc = parse_codex_document(text(restored_config.1.as_deref())?, "Codex CPA configuration")?;
    restore_cpa_provider_identity(&mut restored_doc, &mut state)?;
    state.enabled = false;
    let endpoint = format!("{}/v1", managed_core_loopback_origin(port));
    restored_config.1 = Some(restored_doc.to_string().into_bytes());
    let mut baseline = current.clone();
    baseline.iter_mut().find(|(p, _)| p == &restored_config.0).ok_or("Codex configuration path mismatch")?.1 = restored_config.1.clone();
    let catalog = options.codex_catalog.ok_or("Unable to generate Codex model catalog")?;
    validate_codex_catalog(catalog, model)?;
    let updates = vec![
        AgentFileUpdate {
            path: restored_config.0.clone(),
            after: build_codex_agent_config_with_oauth(
                text(restored_config.1.as_deref())?, &endpoint,
                api_key, model, options.oauth_configuration,
            )?,
        },
        AgentFileUpdate { path: codex_model_catalog_path(home), after: catalog.to_string() },
        build_codex_auth_update(home, api_key, options.oauth_configuration)?,
    ];
    let updated = prepare_config_updates("codex", &config_paths, &baseline, &updates, false)?;
    // Pair this override with the API-key auth image in the same transaction.
    // OAuth credentials must never be implicitly routed through this override.
    if !options.oauth_configuration {
        let mut previous = DocumentMut::new();
        restore_keys(&mut previous, &restored_doc, ["openai_base_url"]);
        state.original_openai_override = Some(previous.to_string());
    }
    native_after[0].1 = Some(encode_state(&state, "Failed to save Codex switch record")?);
    let (mut before, mut after) = (vec![native_before[0].clone()], vec![native_after[0].clone()]);
    for i in [1, 2, 0] { before.push(current[i].clone()); after.push(updated[i].clone()); }
    Ok((before, after))
}

pub(crate) fn is_codex_managed_provider_name(name: &str) -> bool {
    matches!(name, "EasyCLIProxyAPI" | "OpenAI")
}

pub(crate) fn codex_remote_compaction_enabled(home: &Path) -> Result<bool, String> {
    Ok(codex_provider_table(&read_codex_doc(home)?).and_then(|p| toml_str(p, "name")) == Some("OpenAI"))
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSubagentConfig {
    pub enabled: bool,
    pub max_concurrent_threads_per_session: Option<u64>,
    pub default_subagent_model: Option<String>,
    pub default_subagent_reasoning_effort: Option<String>,
    pub interrupt_message: bool,
}

fn read_codex_subagent_config(home: &Path) -> Result<CodexSubagentConfig, String> {
    let doc = read_codex_doc(home)?;
    let agents = doc.get("agents").and_then(Item::as_table);
    let get_str = |k: &str| agents.and_then(|t| t.get(k)).and_then(Item::as_str).map(str::to_string).filter(|v| !v.trim().is_empty());
    Ok(CodexSubagentConfig {
        enabled: agents.and_then(|t| t.get("enabled")).and_then(Item::as_bool).unwrap_or(true),
        max_concurrent_threads_per_session: agents.and_then(|t| t.get("max_concurrent_threads_per_session")).and_then(Item::as_integer).map(|v| v as u64),
        default_subagent_model: get_str("default_subagent_model"),
        default_subagent_reasoning_effort: get_str("default_subagent_reasoning_effort"),
        interrupt_message: agents.and_then(|t| t.get("interrupt_message")).and_then(Item::as_bool).unwrap_or(true),
    })
}

fn write_codex_subagent_config(home: &Path, config: CodexSubagentConfig) -> Result<AgentConfigActionResult, String> {
    if config.max_concurrent_threads_per_session == Some(0) {
        return Err("Maximum concurrent threads must be at least 1".into());
    }
    commit_codex_toml(home, "subagents", |doc| {
        let agents = doc["agents"].or_insert(toml_edit::table()).as_table_mut().ok_or("Codex agents configuration must be a table")?;
        set_codex_table_item(agents, "enabled", toml_edit::value(config.enabled));
        set_codex_table_item(agents, "interrupt_message", toml_edit::value(config.interrupt_message));
        match config.max_concurrent_threads_per_session {
            Some(v) => set_codex_table_item(agents, "max_concurrent_threads_per_session", toml_edit::value(v as i64)),
            None => { agents.remove("max_concurrent_threads_per_session"); }
        }
        for (k, v) in [("default_subagent_model", config.default_subagent_model), ("default_subagent_reasoning_effort", config.default_subagent_reasoning_effort)] {
            match v.filter(|s| !s.trim().is_empty()) {
                Some(v) => set_codex_table_item(agents, k, toml_edit::value(v)),
                None => { agents.remove(k); }
            }
        }
        Ok(())
    })
}

pub(crate) fn switch_codex_remote_compaction(home: &Path, enabled: bool) -> Result<AgentConfigActionResult, String> {
    commit_codex_toml(home, "remote-compaction", |doc| {
        if toml_str(doc.as_table(), "model_provider") != Some(MANAGED_AGENT_PROVIDER_ID) {
            return Err("Apply the CPA configuration and turn off the openai provider identity before changing remote compaction".into());
        }
        if toml_str(doc.as_table(), "profile").is_some_and(|p| !p.trim().is_empty()) {
            return Err("Remove the active Codex profile before changing remote compaction".into());
        }
        check_managed_provider(doc, "Apply the CPA configuration before changing remote compaction")?;
        set_codex_table_item(ensure_codex_provider_table(doc)?, "name", toml_edit::value(if enabled { "OpenAI" } else { "EasyCLIProxyAPI" }));
        Ok(())
    })
}

fn run_locked_codex_action(
    app: &AppHandle, config_directories: Option<AgentConfigDirectories>,
    action: impl FnOnce(&Path) -> Result<AgentConfigActionResult, String>,
) -> Result<AgentConfigActionResult, String> {
    with_agent_dirs_sync(config_directories, || {
        let _guard = lock_agent_config_files()?;
        let result = action(&home_dir(app)?)?;
        app.state::<AgentConfigStatusCache>().clear()?;
        Ok(result)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn set_codex_openai_provider(
    app: AppHandle, enabled: bool, config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    with_agent_dirs(config_directories, async move {
        let home = home_dir(&app)?;
        let dir = codex_configuration_directory(&home);
        let paths = vec![dir.join("config.toml"), dir.join("auth.json")];
        let before = config_images(&paths)?;
        if enabled {
            validate_codex_openai_proxy_auth(
                text(before[0].1.as_deref())?.ok_or("Missing Codex configuration")?,
                text(before[1].1.as_deref())?.ok_or("Missing Codex credentials")?,
            ).await?;
        }
        let _guard = lock_agent_config_files()?;
        if before != config_images(&paths)? {
            return Err("Codex configuration or credentials changed. Refresh and try again".into());
        }
        let result = switch_codex_openai_provider(&home, enabled)?;
        app.state::<AgentConfigStatusCache>().clear()?;
        Ok(result)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) fn close_codex_config_modification(app: AppHandle, config_directories: Option<AgentConfigDirectories>) -> Result<AgentConfigActionResult, String> {
    run_locked_codex_action(&app, config_directories, close_codex_configuration)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn restore_codex_official_config(app: AppHandle, config_directories: Option<AgentConfigDirectories>) -> Result<AgentConfigActionResult, String> {
    run_locked_codex_action(&app, config_directories, |home| switch_codex_native_oauth(home, true))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_codex_remote_compaction(app: AppHandle, enabled: bool, config_directories: Option<AgentConfigDirectories>) -> Result<AgentConfigActionResult, String> {
    run_locked_codex_action(&app, config_directories, |home| switch_codex_remote_compaction(home, enabled))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_codex_subagent_config(app: AppHandle, config_directories: Option<AgentConfigDirectories>) -> Result<CodexSubagentConfig, String> {
    with_agent_dirs_sync(config_directories, || read_codex_subagent_config(&home_dir(&app)?))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_codex_subagent_config(app: AppHandle, config: CodexSubagentConfig, config_directories: Option<AgentConfigDirectories>) -> Result<AgentConfigActionResult, String> {
    run_locked_codex_action(&app, config_directories, |home| write_codex_subagent_config(home, config))
}
