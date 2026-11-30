use super::*;

#[cfg(test)]
mod tests;

pub(crate) const CODEX_NATIVE_OAUTH_STATE_FILE: &str = "cpa-native-oauth.json";
pub(crate) fn write_codex_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::create_dir_all(path.parent().ok_or("Invalid Codex credentials path")?)
            .map_err(|_| "Failed to create Codex credentials directory")?;
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(|_| "Unable to open Codex credentials file")?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|_| "Failed to set Codex credentials file permissions")?;
    }
    write_bytes_directly(path, content)
}

const ROUTING_KEYS: &[&str] = &[
    "model_provider",
    "model",
    "model_catalog_json",
    "openai_base_url",
    "chatgpt_base_url",
    "forced_login_method",
    "profile",
    "cli_auth_credentials_store",
];

#[derive(Default, Serialize, Deserialize)]
struct NativeOAuthState {
    version: u32,
    enabled: bool,
    cpa_settings: String,
    cpa_auth: Option<String>,
    native_auth: Option<String>,
    native_model: Option<String>,
    #[serde(default)]
    original_settings: Option<String>,
    #[serde(default)]
    original_auth: Option<String>,
    #[serde(default)]
    restore_full_routing: bool,
    #[serde(default)]
    original_openai_override: Option<String>,
}

// This is CPA routing under the built-in provider ID, not official direct access.
pub(crate) fn codex_uses_openai_proxy(document: &toml_edit::Document) -> bool {
    document.get("model_provider").and_then(toml_edit::Item::as_str) == Some("openai")
        && codex_provider_table(document).is_some_and(|provider| {
            provider.get("name").and_then(toml_edit::Item::as_str).is_some_and(is_codex_managed_provider_name)
                && document.get("openai_base_url").and_then(toml_edit::Item::as_str).is_some_and(|base| {
                    provider.get("base_url").and_then(toml_edit::Item::as_str) == Some(base)
                })
        })
}

pub(crate) fn codex_openai_proxy_enabled(home: &Path) -> Result<bool, String> {
    let content = read_optional_text(&codex_configuration_directory(home).join("config.toml"))?;
    Ok(codex_uses_openai_proxy(&parse_codex_document(content.as_deref(), "Codex config.toml")?))
}

fn codex_uses_drifted_openai_proxy(document: &toml_edit::Document) -> bool {
    document.get("model_provider").and_then(toml_edit::Item::as_str) == Some("openai")
        && document
            .get("openai_base_url")
            .and_then(toml_edit::Item::as_str)
            .is_some_and(is_managed_agent_base_url)
}

fn restore_cpa_provider_identity(document: &mut toml_edit::Document, state: &mut NativeOAuthState) -> Result<(), String> {
    if !codex_uses_openai_proxy(document) && !codex_uses_drifted_openai_proxy(document) {
        return Ok(());
    }
    let saved = parse_codex_document(state.original_openai_override.as_deref(), "Saved OpenAI provider")?;
    restore_codex_table_item(document.as_table_mut(), Some(saved.as_table()), "openai_base_url");
    document["model_provider"] = toml_edit::value(MANAGED_AGENT_PROVIDER_ID);
    state.original_openai_override = None;
    Ok(())
}

pub(crate) fn restore_codex_proxy_identity_for_removal(document: &mut toml_edit::Document, config_path: &Path) -> Result<(), String> {
    if !codex_uses_openai_proxy(document) { return Ok(()); }
    let mut state = parse_state(read_agent_bytes(&config_path.with_file_name(CODEX_NATIVE_OAUTH_STATE_FILE))?.as_deref())?;
    restore_cpa_provider_identity(document, &mut state)
}

pub(crate) fn switch_codex_openai_provider(home: &Path, enabled: bool) -> Result<AgentConfigActionResult, String> {
    let directory = codex_configuration_directory(home);
    let paths = vec![directory.join(CODEX_NATIVE_OAUTH_STATE_FILE), directory.join("config.toml")];
    let before = config_images(&paths)?;
    let mut state = parse_state(before[0].1.as_deref())?;
    let mut document = parse_codex_document(text(before[1].1.as_deref())?, "Codex config.toml")?;
    let currently_enabled = codex_uses_openai_proxy(&document);
    if native_selected(&document, &state) || (!currently_enabled
        && document.get("model_provider").and_then(toml_edit::Item::as_str) != Some(MANAGED_AGENT_PROVIDER_ID)) {
        return Err("Apply the CPA configuration before changing the provider identity".into());
    }
    if document.get("profile").and_then(toml_edit::Item::as_str).is_some_and(|p| !p.trim().is_empty()) {
        return Err("An active Codex profile can override the provider. Remove the profile selection before switching".into());
    }
    if enabled != currently_enabled {
        if enabled {
            let provider = codex_provider_table(&document).ok_or("Missing CPA provider configuration")?.clone();
            if !provider.get("name").and_then(toml_edit::Item::as_str).is_some_and(is_codex_managed_provider_name)
                || !provider.get("base_url").and_then(toml_edit::Item::as_str).is_some_and(is_managed_agent_base_url) {
                return Err("Apply the CPA configuration before changing the provider identity".into());
            }
            let mut saved = toml_edit::Document::new();
            restore_codex_table_item(saved.as_table_mut(), Some(document.as_table()), "openai_base_url");
            state.original_openai_override = Some(saved.to_string());
            document["openai_base_url"] = provider.get("base_url").cloned().ok_or("Missing CPA endpoint")?;
            document["model_provider"] = toml_edit::value("openai");
        } else {
            restore_cpa_provider_identity(&mut document, &mut state)?;
        }
    }
    let after = vec![
        (paths[0].clone(), Some(serde_json::to_vec_pretty(&state).map_err(|_| "Failed to save provider switch record")?)),
        (paths[1].clone(), Some(document.to_string().into_bytes())),
    ];
    commit_config("codex", &paths, &before, &after, "provider-identity", None)
}

// The built-in provider ignores model_providers.openai overrides. It uses
// auth.json and the top-level openai_base_url, so validate that auth at CPA first.
async fn validate_codex_openai_proxy_auth(config: &str, auth: &str) -> Result<(), String> {
    let document = parse_codex_document(Some(config), "Codex config.toml")?;
    let provider = codex_provider_table(&document).ok_or("Missing CPA provider configuration")?;
    let base = provider.get("base_url").and_then(toml_edit::Item::as_str).ok_or("Missing CPA endpoint")?;
    if !is_managed_agent_base_url(base) {
        return Err("Apply the CPA configuration before changing the provider identity".into());
    }
    let auth = parse_agent_json_object(Some(auth), "Codex auth.json")?;
    let oauth = provider.get("requires_openai_auth").and_then(toml_edit::Item::as_bool) == Some(true);
    let token = if oauth {
        auth.get("tokens").and_then(|tokens| tokens.get("access_token")).and_then(serde_json::Value::as_str)
    } else {
        auth.get("OPENAI_API_KEY").and_then(serde_json::Value::as_str)
    }.filter(|token| !token.trim().is_empty()).ok_or("Missing Codex credentials")?;
    let client = reqwest::Client::builder().no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10)).build()
        .map_err(|_| "Failed to create CPA authentication check")?;
    let mut request = client.get(format!("{}/models", base.trim_end_matches('/'))).bearer_auth(token);
    if oauth {
        if let Some(account) = auth.get("tokens").and_then(|tokens| tokens.get("account_id")).and_then(serde_json::Value::as_str) {
            request = request.header("ChatGPT-Account-ID", account);
        }
    }
    let status = request.send().await.map_err(|_| "Unable to check CPA authentication. Ensure the core is running")?.status();
    if status.is_success() { return Ok(()); }
    if oauth && matches!(status.as_u16(), 401 | 403) {
        return Err("CPA_CODEX_OAUTH_AUTH_UNSUPPORTED".into());
    }
    Err(format!("CPA authentication check failed (HTTP {})", status.as_u16()))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn set_codex_openai_provider(
    app: crate::runtime::AppHandle,
    enabled: bool,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES
        .scope(directories, async move {
            set_codex_openai_provider_in_directories(app, enabled).await
        })
        .await
}

pub(crate) async fn set_codex_openai_provider_in_directories(app: crate::runtime::AppHandle, enabled: bool) -> Result<AgentConfigActionResult, String> {
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    let directory = codex_configuration_directory(&home);
    let paths = vec![directory.join("config.toml"), directory.join("auth.json")];
    let before = config_images(&paths)?;
    if enabled {
        validate_codex_openai_proxy_auth(
            text(before[0].1.as_deref())?.ok_or("Missing Codex configuration")?,
            text(before[1].1.as_deref())?.ok_or("Missing Codex credentials")?,
        ).await?;
    }
    let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Agent configuration file lock is poisoned")?;
    if before != config_images(&paths)? {
        return Err("Codex configuration or credentials changed. Refresh and try again".into());
    }
    let result = switch_codex_openai_provider(&home, enabled)?;
    app.state::<AgentConfigStatusCache>().clear()?;
    Ok(result)
}

fn parse_state(bytes: Option<&[u8]>) -> Result<NativeOAuthState, String> {
    let Some(bytes) = bytes else {
        return Ok(NativeOAuthState {
            version: 1,
            ..Default::default()
        });
    };
    let state: NativeOAuthState = serde_json::from_slice(bytes)
        .map_err(|_| "Unable to read Codex access mode switch record. Check the configuration file".to_string())?;
    if state.version != 1 {
        return Err("Unsupported Codex access mode switch record version".into());
    }
    Ok(state)
}

fn native_selected(document: &toml_edit::Document, state: &NativeOAuthState) -> bool {
    state.enabled
        && document
            .get("model_provider")
            .and_then(toml_edit::Item::as_str)
            == Some("openai")
        && document
            .get("forced_login_method")
            .and_then(toml_edit::Item::as_str)
            == Some("chatgpt")
}

pub(crate) fn codex_native_oauth_enabled(home: &Path) -> Result<bool, String> {
    let directory = codex_configuration_directory(home);
    let state =
        parse_state(read_agent_bytes(&directory.join(CODEX_NATIVE_OAUTH_STATE_FILE))?.as_deref())?;
    if !state.enabled {
        return Ok(false);
    }
    let content = read_optional_text(&directory.join("config.toml"))?;
    let document = parse_codex_document(content.as_deref(), "Codex config.toml")?;
    Ok(native_selected(&document, &state))
}

// Save only the settings changed by this switch. Other user edits survive both directions.
fn routing_settings(document: &toml_edit::Document) -> toml_edit::Document {
    let mut saved = toml_edit::Document::new();
    for key in ROUTING_KEYS {
        restore_codex_table_item(saved.as_table_mut(), Some(document.as_table()), key);
    }
    if let Some(settings) = codex_selected_profile_settings(document) {
        for (key, _) in settings.iter() {
            restore_codex_table_item(saved.as_table_mut(), Some(document.as_table()), key);
        }
        if let Some(name) = document.get("profile").and_then(toml_edit::Item::as_str) {
            ensure_toml_child_table(saved.as_table_mut(), "profiles")
                .insert(name, document["profiles"][name].clone());
        }
    }
    if let Some(openai) = document
        .get("model_providers")
        .and_then(toml_edit::Item::as_table_like)
        .and_then(|table| table.get("openai"))
    {
        ensure_toml_child_table(saved.as_table_mut(), "model_providers")
            .insert("openai", openai.clone());
    }
    saved
}

fn remove_openai_override(document: &mut toml_edit::Document) {
    if let Some(providers) = document
        .get_mut("model_providers")
        .and_then(toml_edit::Item::as_table_like_mut)
    {
        providers.remove("openai");
        if providers.is_empty() {
            document.remove("model_providers");
        }
    }
}

pub(crate) fn codex_has_oauth_tokens(tokens: Option<&serde_json::Value>) -> bool {
    tokens.and_then(serde_json::Value::as_object).is_some_and(|tokens| {
        ["access_token", "refresh_token"].iter().any(|key| {
            tokens.get(*key).and_then(serde_json::Value::as_str)
                .is_some_and(|token| !token.trim().is_empty())
        })
    })
}

fn oauth_auth(content: Option<&str>) -> Result<Option<String>, String> {
    let Some(content) = content else {
        return Ok(None);
    };
    let mut root = parse_agent_json_object(Some(content), "Codex auth.json")?;
    if !codex_has_oauth_tokens(root.get("tokens")) {
        return Ok(None);
    }
    if root.get("auth_mode").and_then(serde_json::Value::as_str) == Some("chatgpt")
        && root
            .get("OPENAI_API_KEY")
            .is_none_or(serde_json::Value::is_null)
    {
        return Ok(Some(content.to_string()));
    }
    root.remove("OPENAI_API_KEY");
    root.insert("auth_mode".into(), serde_json::json!("chatgpt"));
    Ok(Some(render_agent_json(root, "Codex auth.json")?))
}

fn auth_uses_api_key(content: Option<&str>) -> Result<bool, String> {
    let root = parse_agent_json_object(content, "Codex auth.json")?;
    Ok(
        root.get("auth_mode").and_then(serde_json::Value::as_str) == Some("apikey")
            || root
                .get("OPENAI_API_KEY")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|key| !key.trim().is_empty()),
    )
}

// Restore authentication fields only; user edits to other auth.json fields survive.
fn merge_codex_auth(current: Option<&str>, source: Option<&str>) -> Result<Option<String>, String> {
    let mut root = parse_agent_json_object(current, "Codex auth.json")?;
    let original = root.clone();
    let source_content = source;
    let source = parse_agent_json_object(source, "Codex saved auth.json")?;
    for key in ["auth_mode", "OPENAI_API_KEY", "tokens", "last_refresh"] {
        root.remove(key);
        if let Some(value) = source.get(key) {
            root.insert(key.into(), value.clone());
        }
    }
    if root.is_empty() {
        return Ok(None);
    }
    if root == original {
        return Ok(current.map(str::to_string));
    }
    if root == source {
        return Ok(source_content.map(str::to_string));
    }
    Ok(Some(render_agent_json(root, "Codex auth.json")?))
}

pub(crate) fn available_codex_oauth_auth(home: &Path) -> Result<String, String> {
    let directory = codex_configuration_directory(home);
    let current = read_optional_text(&directory.join("auth.json"))?;
    if let Some(auth) = oauth_auth(current.as_deref())? {
        return Ok(auth);
    }
    // A missing/cleared auth file represents logout, not a request to reuse old tokens.
    if auth_uses_api_key(current.as_deref())? {
        let state = parse_state(
            read_agent_bytes(&directory.join(CODEX_NATIVE_OAUTH_STATE_FILE))?.as_deref(),
        )?;
        if let Some(auth) = oauth_auth(state.native_auth.as_deref())? {
            return merge_codex_auth(current.as_deref(), Some(&auth))?
                .ok_or_else(|| CODEX_OAUTH_LOGIN_REQUIRED_ERROR.to_string());
        }
    }
    Err(CODEX_OAUTH_LOGIN_REQUIRED_ERROR.to_string())
}

pub(crate) fn close_codex_configuration(home: &Path) -> Result<AgentConfigActionResult, String> {
    let directory = codex_configuration_directory(home);
    let paths = vec![
        directory.join(CODEX_NATIVE_OAUTH_STATE_FILE),
        directory.join("auth.json"),
        directory.join("config.toml"),
    ];
    let before = config_images(&paths)?;
    let mut state = parse_state(before[0].1.as_deref())?;
    let mut current = parse_codex_document(text(before[2].1.as_deref())?, "Codex config.toml")?;
    restore_cpa_provider_identity(&mut current, &mut state)?;
    let has_cpa_provider = current
        .get("model_provider")
        .and_then(toml_edit::Item::as_str)
        == Some(MANAGED_AGENT_PROVIDER_ID);
    let has_cpa_catalog = current
        .get("model_catalog_json")
        .and_then(toml_edit::Item::as_str)
        == Some(CODEX_MODEL_CATALOG_FILE);
    let has_cpa_model = current
        .get("model")
        .and_then(toml_edit::Item::as_str)
        .is_some_and(|model| {
            model == MANAGED_AGENT_PROVIDER_ID
                || model.starts_with(&format!("{MANAGED_AGENT_PROVIDER_ID}/"))
        });
    if !has_cpa_provider {
        if !has_cpa_catalog && !has_cpa_model && !state.enabled {
            return Ok(action_result(
                "unchanged",
                false,
                None,
                Vec::new(),
                Vec::new(),
            ));
        }
        if let Some(auth) = text(before[1].1.as_deref())? {
            parse_agent_json_object(Some(auth), "Codex auth.json")?;
        }
        if has_cpa_catalog {
            current.remove("model_catalog_json");
        }
        if has_cpa_model {
            current.remove("model");
        }
        state.enabled = false;
        state.original_settings = None;
        state.original_auth = None;
        state.restore_full_routing = false;
        state.original_openai_override = None;
        state.cpa_settings.clear();
        state.cpa_auth = None;
        let next_state = if before[0].1.is_some() {
            Some(
                serde_json::to_vec_pretty(&state)
                    .map_err(|_| "Failed to save Codex switch record")?,
            )
        } else {
            None
        };
        let rendered = current.to_string();
        let after = vec![
            (paths[0].clone(), next_state),
            (paths[1].clone(), before[1].1.clone()),
            (
                paths[2].clone(),
                if rendered.trim().is_empty() {
                    None
                } else {
                    Some(rendered.into_bytes())
                },
            ),
        ];
        let mut result = commit_config("codex", &paths, &before, &after, "close", None)?;
        result.enabled = false;
        return Ok(result);
    }
    let original = state.original_settings.as_deref();
    let restored = build_restored_codex_agent_config(Some(&current.to_string()), original)?;
    let mut document = parse_codex_document(restored.as_deref(), "Codex restored config.toml")?;
    if let Some(original) = original {
        let saved = parse_codex_document(Some(original), "Codex saved settings")?;
        for key in ROUTING_KEYS {
            if state.restore_full_routing || matches!(*key, "forced_login_method" | "profile" | "cli_auth_credentials_store") {
                restore_codex_table_item(document.as_table_mut(), Some(saved.as_table()), key);
            }
        }
        if state.restore_full_routing {
            remove_openai_override(&mut document);
            if let Some(openai) = saved
                .get("model_providers")
                .and_then(toml_edit::Item::as_table_like)
                .and_then(|p| p.get("openai"))
            {
                ensure_toml_child_table(document.as_table_mut(), "model_providers")
                    .insert("openai", openai.clone());
            }
        }
    } else {
        document.remove("forced_login_method");
    }
    let auth = text(before[1].1.as_deref())?;
    let next_auth = if auth_uses_api_key(state.original_auth.as_deref())? {
        merge_codex_auth(auth, state.original_auth.as_deref())?
    } else {
        let oauth = match oauth_auth(auth)? {
            Some(current) => Some(current),
            None if auth_uses_api_key(auth)? => oauth_auth(state.native_auth.as_deref())?,
            None => None,
        };
        merge_codex_auth(auth, oauth.as_deref())?
    };
    state.native_auth = oauth_auth(next_auth.as_deref())?;
    state.enabled = false;
    state.original_settings = None;
    state.original_auth = None;
    state.restore_full_routing = false;
    state.cpa_settings.clear();
    state.cpa_auth = None;
    let rendered = document.to_string();
    let after = vec![
        (
            paths[0].clone(),
            Some(serde_json::to_vec_pretty(&state).map_err(|_| "Failed to save Codex switch record")?),
        ),
        (paths[1].clone(), next_auth.map(String::into_bytes)),
        (
            paths[2].clone(),
            if rendered.trim().is_empty() {
                None
            } else {
                Some(rendered.into_bytes())
            },
        ),
    ];
    let mut result = commit_config("codex", &paths, &before, &after, "close", None)?;
    result.enabled = false;
    Ok(result)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn close_codex_config_modification(
    app: crate::runtime::AppHandle,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES.sync_scope(directories, || {
        close_codex_config_modification_in_directories(app)
    })
}

pub(crate) fn close_codex_config_modification_in_directories(
    app: crate::runtime::AppHandle,
) -> Result<AgentConfigActionResult, String> {
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    let _guard = AGENT_CONFIG_FILE_LOCK
        .lock()
        .map_err(|_| "Agent configuration file lock is poisoned")?;
    let result = close_codex_configuration(&home)?;
    app.state::<AgentConfigStatusCache>().clear()?;
    Ok(result)
}

fn prepare_native_oauth_switch(home: &Path, enabled: bool) -> Result<(Images, Images), String> {
    let directory = codex_configuration_directory(home);
    // Persist the recovery record first, then credentials, and activate routing last.
    // The shared transaction restores all three if any write or validation fails.
    let paths = vec![
        directory.join(CODEX_NATIVE_OAUTH_STATE_FILE),
        directory.join("auth.json"),
        directory.join("config.toml"),
    ];
    let before = config_images(&paths)?;
    let mut state = parse_state(before[0].1.as_deref())?;
    let auth = text(before[1].1.as_deref())?;
    if let Some(auth) = auth {
        parse_agent_json_object(Some(auth), "Codex auth.json")?;
    }
    let mut document = parse_codex_document(text(before[2].1.as_deref())?, "Codex config.toml")?;
    let currently_native = native_selected(&document, &state);
    if !enabled && !currently_native {
        return Ok((before.clone(), before));
    }
    let next_auth = if enabled {
        if currently_native {
            state.native_model = document
                .get("model")
                .and_then(toml_edit::Item::as_str)
                .map(str::to_string);
        } else {
            state.cpa_settings = routing_settings(&document).to_string();
            state.cpa_auth = auth.map(str::to_string);
        }
        let next = match oauth_auth(auth)? {
            Some(current) => Some(current),
            None if !currently_native && auth_uses_api_key(auth)? => {
                oauth_auth(state.native_auth.as_deref())?
            }
            None => None,
        };
        for key in ROUTING_KEYS {
            document.remove(key);
        }
        remove_openai_override(&mut document);
        document["model_provider"] = toml_edit::value("openai");
        document["forced_login_method"] = toml_edit::value("chatgpt");
        if let Some(model) = state.native_model.as_deref() {
            document["model"] = toml_edit::value(model);
        }
        next
    } else {
        // Capture refreshed tokens (or a logout) every time, never reuse an older native cache.
        state.native_auth = oauth_auth(auth)?;
        state.native_model = document
            .get("model")
            .and_then(toml_edit::Item::as_str)
            .map(str::to_string);
        let saved = parse_codex_document(Some(&state.cpa_settings), "Codex CPA access configuration")?;
        for key in ROUTING_KEYS {
            restore_codex_table_item(document.as_table_mut(), Some(saved.as_table()), key);
        }
        remove_openai_override(&mut document);
        if let Some(openai) = saved
            .get("model_providers")
            .and_then(toml_edit::Item::as_table_like)
            .and_then(|providers| providers.get("openai"))
        {
            if !document.contains_key("model_providers") {
                document["model_providers"] = toml_edit::Item::Table(toml_edit::Table::new());
            }
            document["model_providers"]
                .as_table_like_mut()
                .ok_or("Invalid Codex model_providers format")?
                .insert("openai", openai.clone());
        }
        if oauth_auth(state.cpa_auth.as_deref())?.is_some() {
            // CPA's existing OAuth mode shares the current account and its refreshed tokens.
            state.native_auth.clone()
        } else {
            state.cpa_auth.clone()
        }
    };
    state.enabled = enabled;
    let rendered = document.to_string();
    parse_codex_document(Some(&rendered), "Codex config.toml")?;
    let state_bytes =
        serde_json::to_vec_pretty(&state).map_err(|_| "Failed to save Codex access mode switch record")?;
    let after = vec![
        (paths[0].clone(), Some(state_bytes)),
        (paths[1].clone(), next_auth.map(String::into_bytes)),
        (paths[2].clone(), Some(rendered.into_bytes())),
    ];
    Ok((before, after))
}

pub(crate) fn switch_codex_native_oauth(
    home: &Path,
    enabled: bool,
) -> Result<AgentConfigActionResult, String> {
    let (before, after) = prepare_native_oauth_switch(home, enabled)?;
    let paths = before
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<Vec<_>>();
    commit_config("codex", &paths, &before, &after, "native-oauth", None)
}

// Save credentials and the pre-CPA routing in the same transaction as applying CPA.
// Subsequent model/auth updates retain the original routing until Close is used.
pub(crate) fn apply_codex_cpa_configuration(
    home: &Path,
    port: u16,
    api_key: &str,
    model: &str,
    options: AgentConfigurationOptions<'_>,
) -> Result<AgentConfigActionResult, String> {
    let (before, after) = prepare_codex_cpa_configuration(home, port, api_key, model, options)?;
    let paths = before.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>();
    commit_config("codex", &paths, &before, &after, "update", Some(model.to_string()))
}

pub(crate) fn prepare_codex_cpa_configuration(
    home: &Path,
    port: u16,
    api_key: &str,
    model: &str,
    options: AgentConfigurationOptions<'_>,
) -> Result<(Images, Images), String> {
    let (native_before, mut native_after) = prepare_native_oauth_switch(home, false)?;
    let mut state = parse_state(native_after[0].1.as_deref())?;
    let current_document =
        parse_codex_document(text(native_before[2].1.as_deref())?, "Codex config.toml")?;
    let auth = text(native_before[1].1.as_deref())?;
    if !codex_uses_openai_proxy(&current_document) && current_document
        .get("model_provider")
        .and_then(toml_edit::Item::as_str)
        != Some(MANAGED_AGENT_PROVIDER_ID)
    {
        state.restore_full_routing = native_selected(
            &current_document,
            &parse_state(native_before[0].1.as_deref())?,
        );
        state.original_settings = Some(routing_settings(&current_document).to_string());
        state.original_auth = auth.map(str::to_string);
    } else if state.original_settings.is_none() {
        let mut saved = if codex_selected_profile_settings(&current_document).is_some() {
            routing_settings(&current_document)
        } else {
            toml_edit::Document::new()
        };
        for key in ["profile", "cli_auth_credentials_store"] {
            restore_codex_table_item(saved.as_table_mut(), Some(current_document.as_table()), key);
        }
        if !saved.as_table().is_empty() {
            state.original_settings = Some(saved.to_string());
        }
    }
    if let Some(auth) = oauth_auth(auth)? {
        state.native_auth = Some(auth);
    } else if !auth_uses_api_key(auth)? {
        state.native_auth = None;
    }
    let config_paths = config_paths("codex", home)?;
    let current = config_images(&config_paths)?;
    for image in &current {
        if native_before
            .iter()
            .any(|(path, bytes)| path == &image.0 && bytes != &image.1)
        {
            return Err("Configuration was modified by another program. Refresh and try again".into());
        }
    }
    let mut restored_config = native_after[2].clone();
    let mut restored_document =
        parse_codex_document(text(restored_config.1.as_deref())?, "Codex CPA configuration")?;
    restore_cpa_provider_identity(&mut restored_document, &mut state)?;
    state.enabled = false;
    native_after[0].1 =
        Some(serde_json::to_vec_pretty(&state).map_err(|_| "Failed to save Codex switch record")?);
    restored_config.1 = Some(restored_document.to_string().into_bytes());
    let mut baseline = current.clone();
    baseline
        .iter_mut()
        .find(|(path, _)| path == &restored_config.0)
        .ok_or("Codex configuration path mismatch")?
        .1 = restored_config.1.clone();
    let catalog = options.codex_catalog.ok_or("Unable to generate Codex model catalog")?;
    validate_codex_catalog(catalog, model)?;
    let updates = vec![
        AgentFileUpdate {
            path: restored_config.0.clone(),
            after: build_codex_agent_config_with_oauth(
                text(restored_config.1.as_deref())?,
                &format!("{}/v1", managed_core_loopback_origin(port)),
                api_key,
                model,
                options.oauth_configuration,
            )?,
        },
        AgentFileUpdate {
            path: codex_model_catalog_path(home),
            after: catalog.to_string(),
        },
        build_codex_auth_update(home, api_key, options.oauth_configuration)?,
    ];
    let updated = prepare_config_updates("codex", &config_paths, &baseline, &updates, false)?;
    let mut before = vec![native_before[0].clone()];
    let mut after = vec![native_after[0].clone()];
    // Save refreshed OAuth credentials first and activate the CPA provider last.
    for index in [1, 2, 0] {
        before.push(current[index].clone());
        after.push(updated[index].clone());
    }
    Ok((before, after))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn restore_codex_official_config(
    app: crate::runtime::AppHandle,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES.sync_scope(directories, || {
        restore_codex_official_config_in_directories(app)
    })
}

pub(crate) fn restore_codex_official_config_in_directories(
    app: crate::runtime::AppHandle,
) -> Result<AgentConfigActionResult, String> {
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    let _guard = AGENT_CONFIG_FILE_LOCK
        .lock()
        .map_err(|_| "Agent configuration file lock is poisoned")?;
    let result = switch_codex_native_oauth(&home, true)?;
    app.state::<AgentConfigStatusCache>().clear()?;
    Ok(result)
}


pub(crate) fn is_codex_managed_provider_name(name: &str) -> bool {
    matches!(name, "EasyCLIProxyAPI" | "OpenAI")
}

pub(crate) fn codex_remote_compaction_enabled(home: &Path) -> Result<bool, String> {
    let content = read_optional_text(&codex_configuration_directory(home).join("config.toml"))?;
    let document = parse_codex_document(content.as_deref(), "Codex config.toml")?;
    Ok(codex_provider_table(&document)
        .and_then(|p| p.get("name")).and_then(toml_edit::Item::as_str) == Some("OpenAI"))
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

pub(crate) fn read_codex_subagent_config(home: &Path) -> Result<CodexSubagentConfig, String> {
    let content = read_optional_text(&codex_configuration_directory(home).join("config.toml"))?;
    let document = parse_codex_document(content.as_deref(), "Codex config.toml")?;
    let agents = document.get("agents").and_then(toml_edit::Item::as_table);
    let string_value = |key: &str| agents.and_then(|table| table.get(key)).and_then(toml_edit::Item::as_str).map(str::to_string).filter(|value| !value.trim().is_empty());
    Ok(CodexSubagentConfig {
        enabled: agents.and_then(|table| table.get("enabled")).and_then(toml_edit::Item::as_bool).unwrap_or(true),
        max_concurrent_threads_per_session: agents.and_then(|table| table.get("max_concurrent_threads_per_session")).and_then(toml_edit::Item::as_integer).map(|value| value as u64),
        default_subagent_model: string_value("default_subagent_model"),
        default_subagent_reasoning_effort: string_value("default_subagent_reasoning_effort"),
        interrupt_message: agents.and_then(|table| table.get("interrupt_message")).and_then(toml_edit::Item::as_bool).unwrap_or(true),
    })
}

pub(crate) fn write_codex_subagent_config(home: &Path, config: CodexSubagentConfig) -> Result<AgentConfigActionResult, String> {
    if config.max_concurrent_threads_per_session == Some(0) {
        return Err("Maximum concurrent threads must be at least 1".into());
    }
    let path = codex_configuration_directory(home).join("config.toml");
    let paths = vec![path];
    let before = config_images(&paths)?;
    let mut document = parse_codex_document(text(before[0].1.as_deref())?, "Codex config.toml")?;
    let agents = document["agents"].or_insert(toml_edit::table()).as_table_mut().ok_or("Codex agents configuration must be a table")?;
    set_codex_table_item(agents, "enabled", toml_edit::value(config.enabled));
    set_codex_table_item(agents, "interrupt_message", toml_edit::value(config.interrupt_message));
    match config.max_concurrent_threads_per_session {
        Some(value) => set_codex_table_item(agents, "max_concurrent_threads_per_session", toml_edit::value(value as i64)),
        None => { agents.remove("max_concurrent_threads_per_session"); }
    }
    for (key, value) in [("default_subagent_model", config.default_subagent_model), ("default_subagent_reasoning_effort", config.default_subagent_reasoning_effort)] {
        match value.filter(|value| !value.trim().is_empty()) {
            Some(value) => set_codex_table_item(agents, key, toml_edit::value(value)),
            None => { agents.remove(key); }
        }
    }
    let after = vec![(paths[0].clone(), Some(document.to_string().into_bytes()))];
    commit_config("codex", &paths, &before, &after, "subagents", None)
}

pub(crate) fn switch_codex_remote_compaction(home: &Path, enabled: bool) -> Result<AgentConfigActionResult, String> {
    let paths = vec![codex_configuration_directory(home).join("config.toml")];
    let before = config_images(&paths)?;
    let mut document = parse_codex_document(text(before[0].1.as_deref())?, "Codex config.toml")?;
    if document.get("model_provider").and_then(toml_edit::Item::as_str) != Some(MANAGED_AGENT_PROVIDER_ID) {
        return Err("Apply the CPA configuration and turn off the openai provider identity before changing remote compaction".into());
    }
    if document.get("profile").and_then(toml_edit::Item::as_str).is_some_and(|p| !p.trim().is_empty()) {
        return Err("Remove the active Codex profile before changing remote compaction".into());
    }
    let provider = codex_provider_table(&document).ok_or("Missing CPA provider configuration")?;
    if !provider.get("name").and_then(toml_edit::Item::as_str).is_some_and(is_codex_managed_provider_name)
        || !provider.get("base_url").and_then(toml_edit::Item::as_str).is_some_and(is_managed_agent_base_url) {
        return Err("Apply the CPA configuration before changing remote compaction".into());
    }
    set_codex_table_item(ensure_codex_provider_table(&mut document)?, "name",
        toml_edit::value(if enabled { "OpenAI" } else { "EasyCLIProxyAPI" }));
    let after = vec![(paths[0].clone(), Some(document.to_string().into_bytes()))];
    commit_config("codex", &paths, &before, &after, "remote-compaction", None)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_codex_remote_compaction(
    app: crate::runtime::AppHandle,
    enabled: bool,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES.sync_scope(directories, || {
        set_codex_remote_compaction_in_directories(app, enabled)
    })
}

pub(crate) fn set_codex_remote_compaction_in_directories(app: crate::runtime::AppHandle, enabled: bool) -> Result<AgentConfigActionResult, String> {
    let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Agent configuration file lock is poisoned")?;
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    let result = switch_codex_remote_compaction(&home, enabled)?;
    app.state::<AgentConfigStatusCache>().clear()?;
    Ok(result)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_codex_subagent_config(
    app: crate::runtime::AppHandle,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<CodexSubagentConfig, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES.sync_scope(directories, || {
        get_codex_subagent_config_in_directories(app)
    })
}

pub(crate) fn get_codex_subagent_config_in_directories(app: crate::runtime::AppHandle) -> Result<CodexSubagentConfig, String> {
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    read_codex_subagent_config(&home)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_codex_subagent_config(
    app: crate::runtime::AppHandle,
    config: CodexSubagentConfig,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES.sync_scope(directories, || {
        save_codex_subagent_config_in_directories(app, config)
    })
}

pub(crate) fn save_codex_subagent_config_in_directories(app: crate::runtime::AppHandle, config: CodexSubagentConfig) -> Result<AgentConfigActionResult, String> {
    let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Agent configuration file lock is poisoned")?;
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    let result = write_codex_subagent_config(&home, config)?;
    app.state::<AgentConfigStatusCache>().clear()?;
    Ok(result)
}
