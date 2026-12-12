use super::*;

#[cfg(test)]
mod tests;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TemplatePreview { revision: String, files: Vec<String> }

struct TemplatePlan {
    client: String,
    paths: Vec<PathBuf>,
    before: Images,
    after: Images,
    mappings: Option<ClaudeDesktopModelMappings>,
    mapping_revision: String,
    model: String,
    core: Option<(String, String)>,
    preview: TemplatePreview,
}

pub(crate) fn build_codex_template_auth(home: &Path) -> Result<AgentFileUpdate, String> {
    build_codex_auth_update(home, "", true)
}

pub(crate) fn build_pi_template_updates(home: &Path, port: u16, api_key: &str, model: &str) -> Result<Vec<AgentFileUpdate>, String> {
    if port == 0 || api_key.trim().is_empty() { return Err("Invalid CPA address or key".into()); }
    let settings = serde_json::json!({"packages": [PI_CLIPROXYAPI_PACKAGE]}).to_string();
    Ok(vec![
        AgentFileUpdate {
            path: pi_provider_config_path(home),
            after: build_pi_provider_config(None, &agent_effective_loopback_origin(PI_AGENT_ID, port), api_key)?,
        },
        AgentFileUpdate { path: pi_provider_settings_path(home), after: build_pi_provider_settings(&settings, model)? },
    ])
}

pub(crate) async fn resolve_desktop_aliases_yaml(
    config: &GuiConfigFile, before: &str, mappings: &ClaudeDesktopModelMappings, models: &[AgentModelOption],
) -> Result<String, String> {
    match ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml(before, mappings, models, &[]) {
        Ok(after) => Ok(after),
        Err(_) => {
            let defs = fetch_oauth_model_definitions(config).await;
            ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml(before, mappings, models, &defs)
                .map_err(agent_core_error)
        }
    }
}

pub(crate) async fn prepare_desktop_core_update(
    config: &GuiConfigFile, mappings: &mut ClaudeDesktopModelMappings, models: &[AgentModelOption],
) -> Result<(String, String), String> {
    let before = fetch_management_config_yaml(config).await.map_err(agent_core_error)?;
    assign_available_claude_desktop_aliases(mappings, models, &before).map_err(agent_core_error)?;
    let after = resolve_desktop_aliases_yaml(config, &before, mappings, models).await?;
    Ok((before, after))
}

pub(crate) fn agent_core_error(error: String) -> String {
    let n = error.to_ascii_lowercase();
    if n.contains("automatic restoration failed") || n.contains("rollback failed") || n.contains("rollback both failed") {
        format!("Kernel alias or agent configuration write failed, and rollback also failed. Check the current configuration: {error}")
    } else if n.contains("original configuration was restored") {
        format!("Kernel alias or agent configuration write failed. Original configuration was restored. Check the connection and model mapping, then try again: {error}")
    } else if n.contains("configuration changed") {
        "Kernel configuration changed. Preview it again and retry".into()
    } else if n.contains("already used by another model") {
        "Model alias is already used by another model. Choose a different alias and try again".into()
    } else if n.contains("unable to determine") && n.contains("cpa configuration source") && n.contains("model") {
        "Unable to find a valid access source for the original model. Make sure access is enabled and the original model or alias is not blocked, then refresh the model list and try again".into()
    } else if n.starts_with("updated kernel configuration does not match the expected value")
        || n.starts_with("failed to validate updated kernel configuration")
    {
        "Kernel configuration format compatibility check failed. Alias synchronization was canceled, and the original configuration was not written".into()
    } else if n.starts_with("failed to parse kernel yaml configuration") {
        "Invalid kernel YAML configuration format. Check the format and try again".into()
    } else if n.starts_with("management api error (401)") || n.starts_with("management api error (403)")
        || n.starts_with("management interface unavailable")
    {
        "Kernel management interface authentication failed. Check the management key and try again".into()
    } else {
        "Kernel model alias synchronization failed. Check the kernel connection and model mapping".into()
    }
}

pub(crate) async fn commit_agent_with_core<T>(
    config: &GuiConfigFile, mut mappings: Option<ClaudeDesktopModelMappings>, models: &[AgentModelOption],
    commit: impl FnOnce(Option<&ClaudeDesktopModelMappings>) -> Result<T, String>,
) -> Result<T, String> {
    let Some(m) = mappings.as_mut() else { return commit(None); };
    let (before, after) = prepare_desktop_core_update(config, m, models).await?;
    commit_management_alias_config_changes(config, &before, &after, || commit(mappings.as_ref()))
        .await.map_err(agent_core_error)
}

async fn prepare_template_plan(
    config: &GuiConfigFile, home: &Path, client: &str, model: &str, oauth_configuration: bool,
    claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    api_key: Option<&str>,
) -> Result<TemplatePlan, String> {
    let mut paths = config_paths(client, home)?;
    let api_key = resolve_agent_api_key(config, api_key);
    let (model, mappings, before, after, core) = if client == PI_AGENT_ID {
        let model = resolve_pi_default_model(config, model).await?;
        let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Configuration file lock is poisoned")?;
        let before = config_images(&paths)?;
        let updates = build_pi_template_updates(home, config.port, api_key, &model)?;
        let after = prepare_config_updates(client, &paths, &before, &updates, true)?;
        (model, None, before, after, None)
    } else {
        let parsed = AgentClient::parse(client)?;
        let prepared = fetch_agent_models_for_configuration(parsed, config).await?;
        let model = resolve_agent_configuration_model(parsed, &prepared.models, model, claude_desktop_model_mappings.as_ref())?;
        let code_mappings = resolve_claude_code_model_mappings(parsed, &prepared.models, &model, claude_code_model_mappings)?;
        let mut mappings = resolve_claude_desktop_model_mappings(parsed, &prepared.models, &model, claude_desktop_model_mappings)?;
        // `mappings` is only `Some` for `AgentClient::ClaudeDesktop`, so `prepared.models` is already fetched for ClaudeDesktop.
        let core = if let Some(m) = mappings.as_mut() {
            Some(prepare_desktop_core_update(config, m, &prepared.models).await?)
        } else { None };
        let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Configuration file lock is poisoned")?;
        let before = config_images(&paths)?;
        let (before, after) = if parsed == AgentClient::Codex {
            let images = prepare_codex_cpa_configuration(home, config.port, api_key, &model, AgentConfigurationOptions {
                models: &prepared.models, codex_catalog: prepared.codex_catalog.as_deref(),
                oauth_configuration, claude_code_model_mappings: None, claude_desktop_model_mappings: None,
            })?;
            paths = images.0.iter().map(|(p, _)| p.clone()).collect();
            images
        } else {
            let updates = build_agent_template_updates(AgentDefaultConfiguration {
                client: parsed, home, port: config.port, api_key, model: &model, models: &prepared.models,
                codex_catalog: prepared.codex_catalog.as_deref(), oauth_configuration,
                claude_code_model_mappings: code_mappings.as_ref(), claude_desktop_model_mappings: mappings.as_ref(),
            })?;
            let after = prepare_config_updates(client, &paths, &before, &updates, true)?;
            (before, after)
        };
        (model, mappings, before, after, core)
    };
    let mapping_rev = mapping_revision(client, &paths)?;
    let core_rev = core.as_ref().map(|(a, b)| Ok::<_, String>((model_alias_config_revision(a)?, model_alias_config_revision(b)?))).transpose()?;
    let revision = sha256_bytes(
        &serde_json::to_vec(&(image_revision(&before), image_revision(&after), &mapping_rev, &mappings, core_rev))
            .map_err(|_| "Failed to generate template preview")?,
    );
    let preview = TemplatePreview { revision, files: paths.iter().map(|p| path_to_string(p)).collect() };
    Ok(TemplatePlan { client: client.into(), paths, before, after, model, mappings, mapping_revision: mapping_rev, core, preview })
}

async fn execute_template_plan(config: &GuiConfigFile, plan: TemplatePlan, revision: &str) -> Result<AgentConfigActionResult, String> {
    if revision != plan.preview.revision {
        return Err("Configuration or template changed after preview. Preview the base configuration template again".into());
    }
    let commit = || {
        let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Configuration file lock is poisoned")?;
        if mapping_revision(&plan.client, &plan.paths)? != plan.mapping_revision {
            return Err("Model mapping changed. Preview it again".into());
        }
        commit_config_with_mappings(&plan.client, &plan.paths, &plan.before, &plan.after, "template", Some(plan.model.clone()), plan.mappings.clone())
    };
    match &plan.core {
        Some((before, after)) => commit_management_alias_config_changes(config, before, after, commit).await.map_err(agent_core_error),
        None => commit(),
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn preview_agent_config_template(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: Option<u32>,
    app: crate::runtime::AppHandle, client: String, model: String, oauth_configuration: bool,
    claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    api_key: Option<String>, config_directories: Option<AgentConfigDirectories>,
) -> Result<TemplatePreview, String> {
    remote.agent_operation(target_revision, api_key.clone(), async move {
        let dirs = validate_agent_config_directories(config_directories)?;
        AGENT_CONFIG_DIRECTORIES.scope(dirs, async move {
            let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
            let config = app.state::<GuiConfigState>().snapshot()?;
            Ok(prepare_template_plan(
                &config, &home, &client, &model, oauth_configuration,
                claude_code_model_mappings, claude_desktop_model_mappings, api_key.as_deref(),
            ).await?.preview)
        }).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn apply_agent_config_template(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: Option<u32>,
    app: crate::runtime::AppHandle, client: String, model: String, oauth_configuration: bool,
    claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    revision: String, api_key: Option<String>, config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    remote.agent_operation(target_revision, api_key.clone(), async move {
        let dirs = validate_agent_config_directories(config_directories)?;
        AGENT_CONFIG_DIRECTORIES.scope(dirs, async move {
            let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
            let config = app.state::<GuiConfigState>().snapshot()?;
            let plan = prepare_template_plan(
                &config, &home, &client, &model, oauth_configuration,
                claude_code_model_mappings, claude_desktop_model_mappings, api_key.as_deref(),
            ).await?;
            let mut result = execute_template_plan(&config, plan, &revision).await?;
            if client == PI_AGENT_ID {
                let cache_path = pi_provider_models_cache_path(&home);
                let _ = fs::remove_file(&cache_path);
                if clear_pi_provider_auth_credential(&home, PI_CLIPROXYAPI_PROVIDER_ID)? {
                    result.changed_files.push(path_to_string(&pi_provider_auth_path(&home)));
                    result.outcome = "updated".into();
                }
            }
            app.state::<AgentConfigStatusCache>().clear()?;
            Ok(result)
        }).await
    }).await
}
