use super::*;

pub(crate) fn agent_state_path(paths: &[PathBuf]) -> Result<PathBuf, String> {
    let primary = paths.first().ok_or("No agent configuration path is available on the current platform")?;
    let file_name = primary.file_name().and_then(|v| v.to_str())
        .ok_or_else(|| format!("Invalid agent configuration filename: {}", path_to_string(primary)))?;
    Ok(primary.with_file_name(format!("{file_name}.cpa-gui.state.json")))
}

pub(crate) fn agent_managed_paths(client: AgentClient, home: &Path) -> Vec<PathBuf> {
    expected_agent_record_paths(client, &agent_config_paths(client, home))
}

pub(crate) fn read_agent_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    validate_config_path(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(format!(
            "Failed to read agent configuration: {}. Check file permissions or whether the file is in use",
            path_to_string(path)
        )),
    }
}

#[cfg(test)]
fn default_test_model(model: &str) -> AgentModelOption {
    AgentModelOption {
        input_modalities: None, reasoning_levels: Vec::new(), harness_metadata: None,
        name: model.to_string(), alias: None, is_alias: false, context_window: Some(200_000),
    }
}

#[cfg(test)]
pub(crate) fn fresh_agent_contents(client: AgentClient, port: u16, api_key: &str, model: &str) -> Result<Vec<String>, String> {
    let models = [default_test_model(model)];
    fresh_agent_contents_with_oauth(client, port, api_key, model, AgentConfigurationOptions {
        models: &models, codex_catalog: None, oauth_configuration: false,
        claude_code_model_mappings: None, claude_desktop_model_mappings: None,
    })
}

fn fresh_agent_contents_with_oauth(
    client: AgentClient, port: u16, api_key: &str, model: &str, options: AgentConfigurationOptions<'_>,
) -> Result<Vec<String>, String> {
    let AgentConfigurationOptions { models, oauth_configuration, claude_code_model_mappings, claude_desktop_model_mappings, .. } = options;
    let root_base = agent_effective_loopback_origin(client.id(), port);
    let openai_base = format!("{root_base}/v1");
    Ok(match client {
        AgentClient::ClaudeCode => vec![build_claude_agent_config(None, &root_base, api_key, model, models, claude_code_model_mappings)?],
        AgentClient::ClaudeDesktop => vec![
            build_claude_desktop_deployment_config(None)?,
            build_claude_desktop_deployment_config(None)?,
            build_claude_desktop_profile(None, &root_base, api_key, model, models, claude_desktop_model_mappings)?,
            build_claude_desktop_meta(None)?,
        ],
        AgentClient::Codex => vec![build_codex_agent_config_with_oauth(None, &openai_base, api_key, model, oauth_configuration)?],
        AgentClient::OpenCode => vec![build_opencode_agent_config(None, &openai_base, api_key, model, models)?],
        AgentClient::OpenClaw => vec![build_openclaw_agent_config(None, &openai_base, api_key, model, models)?],
        AgentClient::Hermes => vec![build_hermes_agent_config(None, &openai_base, api_key, model, models)?],
        AgentClient::DeepSeekHarness => vec![
            build_deepseek_harness_settings(None, &openai_base, model, models)?,
            build_deepseek_harness_credentials(None, api_key)?,
        ],
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => return Err("Copilot template requires user directory information".into()),
        AgentClient::AntigravityCli => return Err("Antigravity template requires installation and user directory information".into()),
        AgentClient::StepCode => return build_stepcode_template(&openai_base, api_key, model, models),
        AgentClient::WorkBuddy => vec![build_workbuddy_agent_config(None, &openai_base, api_key, model, models)?],
        AgentClient::ZCode => vec![build_zcode_agent_config(None, &openai_base, api_key, model, models)?],
        AgentClient::KimiCode => vec![build_kimi_code_agent_config(None, &openai_base, api_key, model, models)?],
        AgentClient::GrokBuild => vec![build_grok_build_agent_config(None, &openai_base, api_key, model, models)?],
        AgentClient::Omp => vec![build_omp_models_config(None, &openai_base, api_key)?, build_omp_settings_config(None, model)?],
    })
}

#[cfg(test)]
pub(crate) fn commit_agent_configuration(
    client: AgentClient, home: &Path, model: &str, updates: &[AgentFileUpdate],
    outcome: &str, claude_desktop_model_mappings: Option<&ClaudeDesktopModelMappings>,
) -> Result<AgentConfigActionResult, String> {
    let before = config_images(&config_paths(client.id(), home)?)?;
    config_updates(client.id(), home, &before, updates, outcome, Some(model.to_string()), claude_desktop_model_mappings)
}

pub(crate) fn sync_codex_model_catalog_if_configured(
    home: &Path, port: u16, api_key: &str, models: &[AgentModelOption], catalog: &str,
) -> Result<bool, String> {
    let client = AgentClient::Codex;
    let paths = agent_config_paths(client, home);
    let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Agent configuration file lock is poisoned")?;
    if codex_native_oauth_enabled(home)? { return Ok(false); }
    let before = config_images(&config_paths(client.id(), home)?)?;
    validate_config_images(&before)?;
    let (configured, current_model, _) = inspect_agent_managed_config(client, &paths, port, api_key)?;
    if !configured { return Ok(false); }
    let next_model = models.iter()
        .find(|m| current_model.as_deref().is_some_and(|c| m.name.eq_ignore_ascii_case(c)))
        .or_else(|| models.first()).map(|m| m.name.as_str());
    if let Some(m) = next_model {
        validate_codex_catalog(catalog, m)?;
    } else {
        let root: serde_json::Value = serde_json::from_str(catalog)
            .map_err(|e| format!("Invalid Codex model catalog format: {e}"))?;
        if !root.get("models").and_then(serde_json::Value::as_array).is_some_and(Vec::is_empty) {
            return Err("An empty model list must correspond to an empty Codex model catalog".into());
        }
    }
    let catalog_path = codex_model_catalog_path(home);
    let mut updates = Vec::new();
    if read_agent_bytes(&catalog_path)?.as_deref() != Some(catalog.as_bytes()) {
        updates.push(AgentFileUpdate { path: catalog_path, after: catalog.to_string() });
    }
    if current_model.as_deref() != next_model {
        let content = fs::read_to_string(&paths[0]).map_err(|e| format!("Failed to read Codex configuration: {e}"))?;
        let mut doc = content.parse::<toml_edit::DocumentMut>().map_err(|e| format!("Invalid Codex config.toml format: {e}"))?;
        if let Some(m) = next_model { set_codex_table_item(doc.as_table_mut(), "model", toml_edit::value(m)); }
        else { doc.remove("model"); }
        updates.push(AgentFileUpdate { path: paths[0].clone(), after: doc.to_string() });
    }
    if updates.is_empty() { return Ok(false); }
    let result = config_updates(client.id(), home, &before, &updates, "sync", next_model.map(str::to_string), None)?;
    Ok(!result.changed_files.is_empty())
}

#[cfg(test)]
pub(crate) fn apply_agent_configuration(
    client: AgentClient, home: &Path, port: u16, api_key: &str, model: &str,
    models: &[AgentModelOption], codex_catalog: Option<&str>,
) -> Result<AgentConfigActionResult, String> {
    apply_agent_configuration_with_oauth(client, home, port, api_key, model, AgentConfigurationOptions {
        models, codex_catalog, oauth_configuration: false,
        claude_code_model_mappings: None, claude_desktop_model_mappings: None,
    })
}

pub(crate) fn apply_agent_configuration_with_oauth(
    client: AgentClient, home: &Path, port: u16, api_key: &str, model: &str, options: AgentConfigurationOptions<'_>,
) -> Result<AgentConfigActionResult, String> {
    if client == AgentClient::Codex {
        return apply_codex_cpa_configuration(home, port, api_key, model, options);
    }
    if client == AgentClient::DeepSeekHarness {
        return apply_deepseek_harness_configuration(home, port, api_key, model, options.models);
    }
    let before = config_images(&config_paths(client.id(), home)?)?;
    validate_config_images(&before)?;
    let mappings = options.claude_desktop_model_mappings;
    let updates = build_agent_updates_with_oauth(client, home, port, api_key, model, options).map_err(|err| {
        if client == AgentClient::WorkBuddy { err }
        else { "Failed to build configuration. Check its structure, restore from a manual backup, or repair it with the base configuration template".into() }
    })?;
    config_updates(client.id(), home, &before, &updates, "update", Some(model.to_string()), mappings)
}

#[cfg(test)]
pub(crate) fn reset_agent_configuration_to_default(
    client: AgentClient, home: &Path, port: u16, api_key: &str, model: &str, codex_catalog: Option<&str>,
) -> Result<AgentConfigActionResult, String> {
    let models = [default_test_model(model)];
    reset_agent_configuration_to_default_with_oauth(AgentDefaultConfiguration {
        client, home, port, api_key, model, models: &models, codex_catalog,
        oauth_configuration: false, claude_code_model_mappings: None, claude_desktop_model_mappings: None,
    })
}

pub(crate) struct AgentDefaultConfiguration<'a> {
    pub(crate) client: AgentClient,
    pub(crate) home: &'a Path,
    pub(crate) port: u16,
    pub(crate) api_key: &'a str,
    pub(crate) model: &'a str,
    pub(crate) models: &'a [AgentModelOption],
    pub(crate) codex_catalog: Option<&'a str>,
    pub(crate) oauth_configuration: bool,
    pub(crate) claude_code_model_mappings: Option<&'a ClaudeDesktopModelMappings>,
    pub(crate) claude_desktop_model_mappings: Option<&'a ClaudeDesktopModelMappings>,
}

#[cfg(test)]
pub(crate) fn reset_agent_configuration_to_default_with_oauth(
    request: AgentDefaultConfiguration<'_>,
) -> Result<AgentConfigActionResult, String> {
    let (client, home, model) = (request.client, request.home, request.model.to_string());
    let mappings = request.claude_desktop_model_mappings.cloned();
    let before = config_images(&config_paths(client.id(), home)?)?;
    let updates = build_agent_template_updates(request)?;
    config_updates(client.id(), home, &before, &updates, "template", Some(model), mappings.as_ref())
}

pub(crate) fn build_agent_template_updates(request: AgentDefaultConfiguration<'_>) -> Result<Vec<AgentFileUpdate>, String> {
    let AgentDefaultConfiguration {
        client, home, port, api_key, model, models, codex_catalog, oauth_configuration,
        claude_code_model_mappings, claude_desktop_model_mappings,
    } = request;
    let origin = agent_effective_loopback_origin(client.id(), port);
    if matches!(client, AgentClient::CopilotCli | AgentClient::VscodeCopilot) {
        return build_copilot_updates(client, home, &format!("{origin}/v1"), api_key, model, models, true);
    }
    if client == AgentClient::AntigravityCli {
        return build_antigravity_updates(client, home, &origin, api_key, model, models, true);
    }
    let paths = agent_config_paths(client, home);
    let contents = if client == AgentClient::DeepSeekHarness && paths.first().is_some_and(|p| is_cordis_patch_path(p)) {
        vec![
            build_deepseek_harness_cordis_patch_template(&format!("{origin}/v1"), model, models)?,
            build_deepseek_harness_credentials(None, api_key)?,
        ]
    } else {
        fresh_agent_contents_with_oauth(client, port, api_key, model, AgentConfigurationOptions {
            models, codex_catalog, oauth_configuration, claude_code_model_mappings, claude_desktop_model_mappings,
        })?
    };
    if paths.len() != contents.len() { return Err("Base configuration template file count mismatch".into()); }
    let mut updates: Vec<_> = paths.into_iter().zip(contents).map(|(path, after)| AgentFileUpdate { path, after }).collect();
    if client == AgentClient::Codex {
        let catalog = codex_catalog.ok_or("Unable to generate Codex model catalog")?;
        validate_codex_catalog(catalog, model)?;
        updates.push(AgentFileUpdate { path: codex_model_catalog_path(home), after: catalog.to_string() });
        updates.push(if oauth_configuration {
            build_codex_template_auth(home)?
        } else {
            AgentFileUpdate { path: codex_configuration_directory(home).join("auth.json"), after: build_codex_api_auth(api_key)? }
        });
    }
    Ok(updates)
}

pub(crate) fn action_result(
    outcome: &str, enabled: bool, model: Option<String>, changed_files: Vec<String>, conflict_files: Vec<String>,
) -> AgentConfigActionResult {
    AgentConfigActionResult { outcome: outcome.into(), enabled, model, changed_files, conflict_files }
}
