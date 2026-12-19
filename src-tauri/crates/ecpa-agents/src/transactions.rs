use super::*;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

#[cfg(test)]
mod tests;

pub type Images = Vec<(PathBuf, Option<Vec<u8>>)>;

const AGENT_INTEGRATION_STATE_VERSION: u8 = 1;
const AGENT_INTEGRATION_STATE_FILE: &str = "integration-state.json";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentIntegrationState {
    version: u8,
    client: String,
    paths: Vec<PathBuf>,
    // `original` is promoted with user edits; `applied` remains the last CPA-written snapshot.
    original: Images,
    applied: Images,
}

fn integration_managed_paths<'a>(client: &str, paths: &'a [PathBuf]) -> &'a [PathBuf] {
    if client == "deepseek-harness" && paths.len() > 2 { &paths[..2] } else { paths }
}

fn integration_state_path(client: &str, paths: &[PathBuf]) -> Result<PathBuf, String> {
    let managed = integration_managed_paths(client, paths);
    let identity = sha256_bytes(&serde_json::to_vec(managed).map_err(|_| "Failed to generate access configuration marker")?);
    Ok(agent_data_directory(managed)?.join("agents").join(client).join(identity).join(AGENT_INTEGRATION_STATE_FILE))
}

fn parse_integration_state(client: &str, paths: &[PathBuf], bytes: Option<&[u8]>) -> Result<Option<AgentIntegrationState>, String> {
    let Some(bytes) = bytes else { return Ok(None); };
    let state: AgentIntegrationState = serde_json::from_slice(bytes)
        .map_err(|_| "Access configuration merge state is corrupted. Back up the configuration manually first")?;
    let managed = integration_managed_paths(client, paths);
    let valid = |imgs: &Images| imgs.len() == managed.len() && imgs.iter().zip(managed).all(|((p, _), e)| p == e);
    if state.version != AGENT_INTEGRATION_STATE_VERSION || state.client != client || state.paths != managed
        || !valid(&state.original) || !valid(&state.applied)
    {
        return Err("Access configuration merge state does not match the current client. Back up the configuration manually first".into());
    }
    Ok(Some(state))
}

fn integration_state_bytes(state: &AgentIntegrationState) -> Result<Vec<u8>, String> {
    serde_json::to_vec(state).map_err(|_| "Failed to generate access configuration merge state".into())
}

fn merge_user_value(baseline: Option<&Value>, applied: Option<&Value>, current: Option<&Value>) -> Option<Value> {
    if current == applied { return baseline.cloned(); }
    match (applied.and_then(Value::as_object), current.and_then(Value::as_object)) {
        (Some(app), Some(cur)) => {
            let base = baseline.and_then(Value::as_object);
            let keys: BTreeSet<&str> = app.keys().chain(cur.keys())
                .chain(base.into_iter().flat_map(|v| v.keys()))
                .map(String::as_str).collect();
            let mut merged = serde_json::Map::new();
            for k in keys {
                if let Some(v) = merge_user_value(base.and_then(|b| b.get(k)), app.get(k), cur.get(k)) {
                    merged.insert(k.to_string(), v);
                }
            }
            Some(Value::Object(merged))
        }
        _ => current.cloned(),
    }
}

fn merge_user_image(
    client: &str, path: &Path, baseline: Option<&[u8]>, applied: Option<&[u8]>, current: Option<&[u8]>,
) -> Result<Option<Vec<u8>>, String> {
    if current == applied { return Ok(baseline.map(ToOwned::to_owned)); }
    let Some(cur_bytes) = current else { return Ok(None); };
    let cur_text = std::str::from_utf8(cur_bytes)
        .map_err(|_| format!("Configuration is not UTF-8 text: {}", path_to_string(path)))?;
    let parse_opt = |b: Option<&[u8]>, msg: &str| -> Result<Value, String> {
        parse(path, b.map(|b| std::str::from_utf8(b).map_err(|_| msg.to_string())).transpose()?)
    };
    let applied_val = parse_opt(applied, "Access state is not UTF-8 text")?;
    let current_val = parse(path, Some(cur_text))?;
    let baseline_val = parse_opt(baseline, "Original state is not UTF-8 text")?;
    if client == "vscode-copilot" {
        return render(path, &merge_copilot_groups_original(&baseline_val, &current_val)).map(|s| Some(s.into_bytes()));
    }
    let mut merged = merge_user_value(baseline.map(|_| &baseline_val), applied.map(|_| &applied_val), Some(&current_val));
    if client == "workbuddy" {
        if let Some(m) = &mut merged { merge_workbuddy_visibility(&baseline_val, &applied_val, &current_val, m); }
    }
    merged.map(|v| render(path, &v).map(String::into_bytes)).transpose()
}

fn promote_user_changes(client: &str, paths: &[PathBuf], baseline: &Images, applied: &Images, current: &Images) -> Result<Images, String> {
    paths.iter().zip(baseline).zip(applied).zip(current)
        .map(|(((p, (_, b)), (_, a)), (_, c))| Ok((p.clone(), merge_user_image(client, p, b.as_deref(), a.as_deref(), c.as_deref())?)))
        .collect()
}

pub(crate) fn prepare_recorded_integration_restore(
    client: AgentClient, paths: &[PathBuf], current: &Images,
) -> Result<Option<Images>, String> {
    let state_path = integration_state_path(client.id(), paths)?;
    let Some(state) = parse_integration_state(client.id(), paths, read_agent_bytes(&state_path)?.as_deref())? else {
        return Ok(None);
    };
    let effective_orig = promote_user_changes(client.id(), paths, &state.original, &state.applied, current)?;
    current.iter().zip(&effective_orig).map(|((path, cur), (_, orig))| {
        Ok((path.clone(), build_agent_session_restored_bytes_with_preference(client, paths, path, cur.as_deref(), orig.as_deref(), false)?))
    }).collect::<Result<Images, _>>().map(Some)
}

pub fn config_paths(client: &str, home: &Path) -> Result<Vec<PathBuf>, String> {
    if client == PI_AGENT_ID {
        return Ok(vec![pi_provider_config_path(home), pi_provider_settings_path(home)]);
    }
    let client = AgentClient::parse(client)?;
    if !client.supported_platform() {
        return Err("The current platform does not support this agent configuration".into());
    }
    Ok(expected_agent_record_paths(client, &agent_config_paths(client, home)))
}

pub(crate) fn validate_config_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err("Configuration path must be absolute and remain within bounds".into());
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) => {
                if path_has_reparse_point(&meta) && !relocated_configuration_root_allowed(ancestor) {
                    return Err(format!("Configuration path cannot contain symbolic links: {}", path_to_string(ancestor)));
                }
                if ancestor == path && !meta.is_file() {
                    return Err("Configuration path is not a regular file".into());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err("Unable to check configuration path".into()),
        }
    }
    Ok(())
}

fn path_has_reparse_point(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() { return true; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return meta.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    false
}

fn canonical_link_location(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    let parent = path.parent()?;
    Some(fs::canonicalize(parent).ok()?.join(name))
}

/// A configuration root may itself be relocated with a symlink or junction.
/// Deeper links are still rejected so a file inside that root cannot escape it.
fn relocated_configuration_root_allowed(path: &Path) -> bool {
    if fs::canonicalize(path).is_err() {
        return false;
    }
    if std::env::temp_dir().ancestors().any(|a| a == path) {
        return true;
    }
    #[cfg(windows)]
    let home_var = "USERPROFILE";
    #[cfg(not(windows))]
    let home_var = "HOME";
    let Some(home) = env::var_os(home_var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return false;
    };
    if home.ancestors().any(|a| a == path) {
        return true;
    }
    let path_location = canonical_link_location(path);
    configuration_root_candidates(&home).into_iter().any(|root| {
        root == path
            || path_location
                .as_ref()
                .is_some_and(|loc| canonical_link_location(&root).as_ref() == Some(loc))
    })
}

fn configuration_root_candidates(home: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = [
        ".claude", ".copilot", ".codex", ".config/opencode", ".openclaw", ".hermes", ".dsh",
        ".workbuddy", ".workbuddy-ai", ".gemini", ".gemini/antigravity-cli", ".zcode", ".zcode/v2",
        ".kimi-code", ".grok", ".omp", ".omp/agent", ".pi", ".pi/agent", ".minimax",
    ].into_iter().map(|rel| home.join(rel)).collect();
    if let Some(custom) = zcode_data_base_dir(home) {
        roots.push(custom.join(".zcode"));
        roots.push(custom.join(".zcode").join("v2"));
    }
    for first in [
        stepcode_config_paths(home),
        copilot_config_paths(AgentClient::VscodeCopilot, home),
        copilot_config_paths(AgentClient::CopilotCli, home),
    ] {
        if let Some(parent) = first[0].parent() { roots.push(parent.to_path_buf()); }
    }
    #[cfg(target_os = "macos")]
    {
        let support = home.join("Library/Application Support");
        roots.extend([support.join("Claude"), support.join("Claude-3p")]);
    }
    #[cfg(target_os = "windows")]
    {
        let local = env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join("AppData/Local"));
        roots.extend([local.join("Claude"), local.join("Claude-3p"), local.join("hermes")]);
    }
    #[cfg(target_os = "linux")]
    {
        let cfg = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        roots.extend([cfg.join("Claude"), cfg.join("Claude-3p")]);
    }
    for name in [
        "CODEX_HOME", "OPENCODE_CONFIG", "XDG_CONFIG_HOME", "OPENCLAW_CONFIG_PATH",
        "OPENCLAW_STATE_DIR", "OPENCLAW_HOME", "KIMI_CODE_HOME", "GROK_HOME",
        "PI_CODING_AGENT_DIR", "DSH_HOME", "HERMES_HOME", "WORKBUDDY_CONFIG_DIR",
        "CODEBUDDY_CONFIG_DIR", "MINIMAX_DATA_DIR",
    ] {
        if let Some(p) = env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute()) { roots.push(p); }
    }
    if let Ok(custom) = AGENT_CONFIG_DIRECTORIES.try_with(|d| d.values().map(PathBuf::from).collect::<Vec<_>>()) {
        roots.extend(custom);
    }
    roots
}

pub fn config_images(paths: &[PathBuf]) -> Result<Images, String> {
    paths.iter().map(|p| Ok((p.clone(), read_agent_bytes(p)?))).collect()
}

pub(crate) fn image_hash(bytes: Option<&[u8]>) -> String {
    bytes.map(sha256_bytes).unwrap_or_else(|| "missing".into())
}

pub(crate) fn image_revision(images: &Images) -> String {
    let entries: Vec<_> = images.iter().map(|(p, b)| (p, image_hash(b.as_deref()))).collect();
    sha256_bytes(&serde_json::to_vec(&entries).expect("image hashes serialize"))
}

pub(crate) fn write_config_images(client: &str, images: &Images) -> Result<(), String> {
    for (path, bytes) in images {
        if read_agent_bytes(path)? == *bytes { continue; }
        if let Some(bytes) = bytes {
            if path.file_name().and_then(|n| n.to_str()) == Some(AGENT_INTEGRATION_STATE_FILE) {
                write_codex_private_file(path, bytes)?;
            } else if client == PI_AGENT_ID {
                write_bytes_directly(path, bytes)?;
            } else {
                write_agent_configuration_file(AgentClient::parse(client)?, path, bytes)?;
            }
        } else {
            fs::remove_file(path).map_err(|_| "Failed to delete configuration file".to_string())?;
        }
        if read_agent_bytes(path)? != *bytes {
            return Err("Configuration post-write verification failed".into());
        }
    }
    Ok(())
}

pub fn commit_config(
    client: &str, paths: &[PathBuf], before: &Images, after: &Images, _source: &str, model: Option<String>,
) -> Result<AgentConfigActionResult, String> {
    commit_config_with_mappings(client, paths, before, after, _source, model, None)
}

pub(crate) fn commit_config_with_mappings(
    client: &str, paths: &[PathBuf], before: &Images, after: &Images,
    source: &str, model: Option<String>, mappings: Option<ClaudeDesktopModelMappings>,
) -> Result<AgentConfigActionResult, String> {
    commit_config_transaction(client, paths, before, after, source, model, mappings, &mut write_config_images, true)
}

#[cfg(test)]
pub(crate) fn commit_config_with_writer(
    client: &str, paths: &[PathBuf], before: &Images, after: &Images,
    source: &str, model: Option<String>, mappings: Option<ClaudeDesktopModelMappings>,
    writer: &mut impl FnMut(&str, &Images) -> Result<(), String>,
) -> Result<AgentConfigActionResult, String> {
    commit_config_transaction(client, paths, before, after, source, model, mappings, writer, false)
}

fn commit_config_transaction(
    client: &str, paths: &[PathBuf], before: &Images, after: &Images,
    source: &str, model: Option<String>, mappings: Option<ClaudeDesktopModelMappings>,
    writer: &mut impl FnMut(&str, &Images) -> Result<(), String>, checked: bool,
) -> Result<AgentConfigActionResult, String> {
    let matches_paths = |imgs: &Images| imgs.len() == paths.len() && imgs.iter().zip(paths).all(|((p, _), e)| p == e);
    if !matches_paths(before) || !matches_paths(after) {
        return Err("Configuration update path mismatch".into());
    }
    if config_images(paths)? != *before {
        return Err("Configuration was modified by another program. Refresh and try again".into());
    }
    let mut previous = before.clone();
    let mut target = after.clone();
    if client != PI_AGENT_ID && client != AgentClient::Codex.id() {
        let managed = integration_managed_paths(client, paths);
        let mlen = managed.len();
        let state_path = integration_state_path(client, paths)?;
        let state_before = read_agent_bytes(&state_path)?;
        let cur_state = parse_integration_state(client, paths, state_before.as_deref())?;
        let state_after = match source {
            "update" => {
                let parsed_client = AgentClient::parse(client)?;
                let next = if let Some(state) = cur_state {
                    let original = promote_user_changes(client, managed, &state.original, &state.applied, &before[..mlen].to_vec())?;
                    Some(AgentIntegrationState {
                        version: AGENT_INTEGRATION_STATE_VERSION, client: client.into(),
                        paths: managed.to_vec(), original, applied: after[..mlen].to_vec(),
                    })
                } else if before[..mlen] != after[..mlen] && !agent_has_managed_marker(parsed_client, managed)? {
                    Some(AgentIntegrationState {
                        version: AGENT_INTEGRATION_STATE_VERSION, client: client.into(),
                        paths: managed.to_vec(), original: before[..mlen].to_vec(), applied: after[..mlen].to_vec(),
                    })
                } else { None };
                next.as_ref().map(integration_state_bytes).transpose()?
            }
            "clear-integration" | "restore" | "template" => None,
            _ => state_before.clone(),
        };
        previous.push((state_path.clone(), state_before));
        target.push((state_path, state_after));
    }
    if source == "clear-integration" {
        let state_path = agent_state_path(paths)?;
        previous.push((state_path.clone(), read_agent_bytes(&state_path)?));
        target.push((state_path, None));
    }
    if client == "deepseek-harness" && matches!(source, "template" | "restore" | "clear-integration") {
        let state_path = deepseek_harness_catalog_state_path(paths)?;
        previous.push((state_path.clone(), read_agent_bytes(&state_path)?));
        target.push((state_path, if source == "template" { Some(deepseek_harness_template_catalog_state(after)?) } else { None }));
    }
    if client == "claude-desktop" {
        let state_path = desktop_mapping_path(paths)?;
        let next = match source {
            "clear-integration" => None,
            "restore" => mappings,
            _ => mappings.or_else(|| matching_desktop_mappings(paths, after)),
        };
        previous.push((state_path.clone(), read_agent_bytes(&state_path)?));
        target.push((state_path, desktop_mapping_bytes(after, next.as_ref())?));
    }

    let changed: Vec<String> = previous.iter().zip(&target)
        .filter(|((_, a), (_, b))| a != b)
        .map(|((p, _), _)| path_to_string(p)).collect();
    if changed.is_empty() {
        return Ok(action_result("unchanged", true, model, Vec::new(), Vec::new()));
    }
    let all_paths: Vec<PathBuf> = previous.iter().map(|(p, _)| p.clone()).collect();
    let mut attempted = Vec::new();
    let result = (if checked {
        (|| {
            for (idx, ((path, old), (_, next))) in previous.iter().zip(&target).enumerate() {
                if read_agent_bytes(path)? != *old {
                    return Err("Configuration was modified by another program".into());
                }
                if old == next { continue; }
                let written = writer(client, &vec![target[idx].clone()]);
                attempted.push((idx, read_agent_bytes(path)));
                written?;
            }
            Ok(())
        })()
    } else {
        writer(client, &target)
    }).and_then(|_| {
        if config_images(&all_paths)? == target { Ok(()) } else { Err("Configuration post-write verification failed".into()) }
    });
    if result.is_err() {
        let rollback = (if checked {
            let mut failed = false;
            for (idx, observed) in attempted.into_iter().rev() {
                let (path, _) = &previous[idx];
                if observed.is_err() || read_agent_bytes(path) != observed { failed = true; continue; }
                failed |= writer(client, &vec![previous[idx].clone()]).is_err();
            }
            if failed { Err("Rollback failed".into()) } else { Ok(()) }
        } else {
            writer(client, &previous)
        }).and_then(|_| {
            if config_images(&all_paths)? == previous { Ok(()) } else { Err("Rollback verification failed".into()) }
        });
        return Err(if rollback.is_ok() {
            "Configuration write failed; this change was rolled back"
        } else {
            "Configuration write and rollback both failed. Check the configuration and restore it from a manual backup or repair it with the base configuration template"
        }.into());
    }
    Ok(action_result("updated", true, model, changed, Vec::new()))
}

fn is_allowed_array_path(path: &Path) -> bool {
    path.file_name().is_some_and(|n| {
        n == "models.json" || n == "chatLanguageModels.json" || n == "cordis.patch.yml" || n == "cordis.patch.yaml"
    })
}

fn parse_and_validate_client_image(client: &str, path: &Path, bytes: Option<&[u8]>) -> Result<Value, String> {
    let content = text(bytes)?;
    let ext = path.extension().and_then(|e| e.to_str());
    let is_structured_non_json = matches!(ext, Some("toml" | "yaml" | "yml"));
    if client == "vscode-copilot" {
        let value = parse(path, content)?;
        validate_copilot_groups_image(path, content)?;
        return Ok(value);
    }
    if client == "workbuddy" {
        let value = parse(path, content)?;
        parse_workbuddy_config(content)?;
        return Ok(value);
    }
    let value = if !is_structured_non_json && !matches!(client, "opencode" | "openclaw") {
        match content {
            None => json!({}),
            Some(raw) => {
                let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
                let v = serde_json::from_str::<Value>(trimmed).map_err(|_| {
                    if json5::from_str::<Value>(trimmed).is_ok() {
                        "Invalid configuration JSON. Restore it from a manual backup or repair it with the base configuration template".to_string()
                    } else {
                        format!("Invalid {} configuration format. Restore it from a manual backup or repair it with the base configuration template", path_to_string(path))
                    }
                })?;
                if !v.is_object() && !(is_allowed_array_path(path) && v.is_array()) {
                    return Err(format!("{} configuration root must be an object", path_to_string(path)));
                }
                v
            }
        }
    } else {
        parse(path, content)?
    };
    if !value.is_object() && !(is_allowed_array_path(path) && value.is_array()) {
        return Err("Configuration root must be an object".into());
    }
    Ok(value)
}

pub(crate) fn validate_config_images(images: &Images) -> Result<(), String> {
    for (path, bytes) in images { parse(path, text(bytes.as_deref())?)?; }
    Ok(())
}

pub(crate) fn validate_client_config_images(client: &str, images: &Images) -> Result<(), String> {
    for (path, bytes) in images {
        parse_and_validate_client_image(client, path, bytes.as_deref())?;
    }
    Ok(())
}

pub(crate) fn prepare_config_updates(
    client: &str, paths: &[PathBuf], before: &Images, updates: &[AgentFileUpdate], template: bool,
) -> Result<Images, String> {
    // Parse & validate `before` images once (instead of 3-4x across validate + loop).
    let parsed_before: Option<Vec<Value>> = if !template {
        Some(before.iter().map(|(p, b)| parse_and_validate_client_image(client, p, b.as_deref())).collect::<Result<_, _>>()?)
    } else {
        None
    };
    let mut after = before.clone();
    let mut updated_indices = vec![false; after.len()];
    for update in updates {
        let idx = after.iter().position(|(p, _)| p == &update.path)
            .ok_or("Configuration update path mismatch")?;
        let mut rendered = update.after.clone();
        let mut generated = parse(&update.path, Some(&rendered))?;
        if template && is_cordis_patch_path(&update.path) && !generated.is_array() {
            return Err(format!("DSH Cordis profile patch must be a top-level YAML array: {}", path_to_string(&update.path)));
        }
        if let Some(originals) = &parsed_before {
            let original = &originals[idx];
            if client == "codex" && update.path.file_name().and_then(|v| v.to_str()) == Some(CODEX_MODEL_CATALOG_FILE) {
                let mut merged = original.clone();
                set(&mut merged, &["models".into()], generated.get("models"));
                if merged != generated {
                    generated = merged;
                    rendered = render(&update.path, &generated)?;
                }
            }
            let built = generated.clone();
            preserve_model_extensions(client, &update.path, original, &mut generated);
            if generated != built { rendered = render(&update.path, &generated)?; }
            validate_unmanaged_preserved(client, paths, &update.path, original, &generated)?;
            if after[idx].1.is_some() && *original == generated { continue; }
        }
        after[idx].1 = Some(rendered.into_bytes());
        updated_indices[idx] = true;
    }
    if template && (updates.len() != paths.len() || paths.iter().any(|p| updates.iter().filter(|u| &u.path == p).count() != 1)) {
        return Err("Base configuration template must cover the entire file group".into());
    }
    for (idx, (path, bytes)) in after.iter().enumerate() {
        if template || updated_indices[idx] {
            parse_and_validate_client_image(client, path, bytes.as_deref())?;
        }
    }
    Ok(after)
}

fn preserve_model_extensions(client: &str, path: &Path, before: &Value, after: &mut Value) {
    fn fill_missing(before: &Value, after: &mut Value) {
        if let (Some(old), Some(new)) = (before.as_object(), after.as_object_mut()) {
            for (k, v) in old {
                if let Some(next) = new.get_mut(k) { fill_missing(v, next); }
                else { new.insert(k.clone(), v.clone()); }
            }
        }
    }
    fn merge_entry(client: &str, before: &Value, after: &mut Value) {
        let mut ext = before.clone();
        let owned: &[&str] = match client {
            "claude-desktop" => &["name", "labelOverride", "anthropicFamilyTier", "isFamilyDefault", "contextWindow", "supports1m", "prefer1m", "behavesAs"],
            "opencode" => &["name"],
            "openclaw" => &["id", "name", "alias"],
            "deepseek-harness" => &["id", "name", "contextWindow", "input", "maxTokens", "reasoningEfforts", "compat"],
            "kimi-code" => &["provider", "model", "display_name", "max_context_size", "capabilities"],
            "grok-build" => &["model", "base_url", "name", "api_key", "api_backend", "context_window"],
            _ => &[],
        };
        if let Some(obj) = ext.as_object_mut() {
            if client == "codex" { obj.retain(|k, _| !codex_catalog::is_managed_model_field(k)); }
            for k in owned { obj.remove(*k); }
        }
        fill_missing(&ext, after);
    }
    fn inventory(client: &str, before: &Value, after: &mut Value) {
        fn identity(v: &Value) -> Option<&str> {
            ["id", "slug", "name"].into_iter().find_map(|k| v.get(k)?.as_str())
        }
        if let (Some(old), Some(new)) = (before.as_array(), after.as_array_mut()) {
            // O(N+M) borrowed-key index (preserves first-match semantics of `.iter().find()`).
            let mut by_id: HashMap<&str, &Value> = HashMap::with_capacity(old.len());
            for item in old {
                if let Some(id) = identity(item) { by_id.entry(id).or_insert(item); }
            }
            for entry in new {
                if let Some(old_item) = identity(entry).and_then(|id| by_id.get(id).copied()) {
                    merge_entry(client, old_item, entry);
                }
            }
        } else if let (Some(old), Some(new)) = (before.as_object(), after.as_object_mut()) {
            for (k, entry) in new {
                if let Some(old_item) = old.get(k) { merge_entry(client, old_item, entry); }
            }
        }
    }
    let pointers: &[&str] = match client {
        "codex" if path.file_name().and_then(|v| v.to_str()) == Some(CODEX_MODEL_CATALOG_FILE) => &["/models"],
        "claude-desktop" => &["/inferenceModels"],
        "opencode" => &["/provider/cpa-gui/models"],
        "openclaw" => &["/models/providers/cpa-gui/models", "/agents/defaults/models"],
        "kimi-code" => &["/models"],
        "grok-build" => &["/model"],
        _ => &[],
    };
    for ptr in pointers {
        if let (Some(old), Some(new)) = (before.pointer(ptr), after.pointer_mut(ptr)) { inventory(client, old, new); }
    }
    if client == "deepseek-harness" {
        let ptr = format!("/llm-pi-ai/providers/{DEEPSEEK_HARNESS_PROVIDER_ID}/models");
        if let (Some(old), Some(new)) = (before.pointer(&ptr), after.pointer_mut(&ptr)) {
            inventory(client, old, new);
        } else if let (Some(old_arr), Some(new_arr)) = (before.as_array(), after.as_array_mut()) {
            let old_m = old_arr.iter().find(|e| e.get("id").and_then(Value::as_str) == Some("llm-pi-ai"))
                .and_then(|e| e.pointer(&format!("/config/providers/{DEEPSEEK_HARNESS_PROVIDER_ID}/models")));
            let new_m = new_arr.iter_mut().find(|e| e.get("id").and_then(Value::as_str) == Some("llm-pi-ai"))
                .and_then(|e| e.pointer_mut(&format!("/config/providers/{DEEPSEEK_HARNESS_PROVIDER_ID}/models")));
            if let (Some(o), Some(n)) = (old_m, new_m) { inventory(client, o, n); }
        }
    }
    if client == "hermes" {
        let old = before.get("custom_providers").and_then(Value::as_array)
            .and_then(|ps| ps.iter().find(|p| p.get("name").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)))
            .and_then(|p| p.get("models"));
        let new = after.get_mut("custom_providers").and_then(Value::as_array_mut)
            .and_then(|ps| ps.iter_mut().find(|p| p.get("name").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)))
            .and_then(|p| p.get_mut("models"));
        if let (Some(o), Some(n)) = (old, new) { inventory(client, o, n); }
    }
}

pub(crate) fn config_updates(
    client: &str, home: &Path, before: &Images, updates: &[AgentFileUpdate],
    source: &str, model: Option<String>, mappings: Option<&ClaudeDesktopModelMappings>,
) -> Result<AgentConfigActionResult, String> {
    let paths = config_paths(client, home)?;
    let after = prepare_config_updates(client, &paths, before, updates, source == "template")?;
    commit_config_with_mappings(client, &paths, before, &after, source, model, mappings.cloned())
}

pub(crate) fn config_package_operation(home: &Path, _source: &str, operation: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Configuration file lock is poisoned")?;
    let paths = config_paths(PI_AGENT_ID, home)?;
    let before = config_images(&paths)?;
    validate_config_images(&before)?;
    if let Err(err) = operation().and_then(|_| validate_config_images(&config_images(&paths)?)) {
        return match write_config_images(PI_AGENT_ID, &before) {
            Ok(()) => Err(format!("Plugin operation failed; this configuration change was rolled back: {err}")),
            Err(_) => Err(format!("Plugin operation and configuration rollback both failed. Check the configuration: {err}")),
        };
    }
    Ok(())
}

fn validate_unmanaged_preserved(
    client: &str, paths: &[PathBuf], path: &Path, before: &Value, after: &Value,
) -> Result<(), String> {
    match client {
        "workbuddy" => return validate_workbuddy_unmanaged_preserved(before, after),
        "vscode-copilot" => return validate_copilot_groups_preserved(before, after),
        "stepcode" => return validate_stepcode_unmanaged(path, before, after),
        _ => {}
    }
    // The API-key transaction owns the built-in endpoint only while it exactly
    // matches the managed local or selected remote route.
    let api_history_route = client == "codex"
        && after.get("model_provider").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)
        && after.pointer(&format!("/model_providers/{MANAGED_AGENT_PROVIDER_ID}")).is_some_and(|p| {
            p.get("requires_openai_auth").and_then(Value::as_bool) != Some(true)
                && p.get("name").and_then(Value::as_str).is_some_and(is_codex_managed_provider_name)
                && p.get("base_url") == after.get("openai_base_url")
                && p.get("base_url").and_then(Value::as_str).is_some_and(|url| {
                    remote_cpa::AGENT_ORIGIN.try_with(|origin| url.strip_suffix("/v1") == Some(origin.as_str()))
                        .unwrap_or_else(|_| is_managed_agent_base_url(url))
                })
        });
    let project = |val: &Value| -> Result<Value, String> {
        let mut value = val.clone();
        if client == "codex" && path.file_name().and_then(|v| v.to_str()) == Some("config.toml") {
            let doc = parse_codex_document(Some(&render(path, &value)?), "Codex configuration")?;
            if let Some(settings) = codex_selected_profile_settings(&doc) {
                let parsed = parse(path, Some(&settings.to_string()))?;
                if let (Some(root), Some(sel)) = (value.as_object_mut(), parsed.as_object()) { root.extend(sel.clone()); }
            }
            if api_history_route || codex_uses_openai_proxy(&doc) {
                if let Some(root) = value.as_object_mut() { root.remove("openai_base_url"); }
            }
        }
        if client == "claude-desktop" && paths.get(3).is_some_and(|p| p == path) {
            if let Some(root) = value.as_object_mut() { repair_claude_desktop_meta_names(root); }
        }
        if client == "claude-code" {
            if let Some(root) = value.as_object_mut() {
                for k in ["model", "modelSettings", "autoCompactWindow", "autoCompactEnabled"] { root.remove(k); }
            }
            if let Some(env) = value.get_mut("env").and_then(Value::as_object_mut) {
                env.retain(|k, _| !matches!(k.as_str(),
                    "CLAUDE_CODE_SUBAGENT_MODEL" | CLAUDE_CODE_MANAGED_MODEL_SETTINGS_ENV | CLAUDE_CODE_MANAGED_STARTUP_MODEL_ENV
                    | "CLAUDE_CODE_EFFORT_LEVEL" | "EASYCLIPROXY_MANAGE_CLAUDE_CODE_DEFAULT_MODEL"
                    | "EASYCLIPROXY_MANAGE_CLAUDE_CODE_SUBAGENT_MODEL"
                ) && !k.starts_with("ANTHROPIC_DEFAULT_") && !k.starts_with("ANTHROPIC_MODEL_") && !k.starts_with("ANTHROPIC_CUSTOM_MODEL_OPTION"));
            }
        }
        if client == "deepseek-harness" {
            if path == &paths[0] {
                if let Some(seq) = value.as_array_mut() {
                    let mut remove_idx = Vec::new();
                    for (i, entry) in seq.iter_mut().enumerate() {
                        match entry.get("id").and_then(Value::as_str).map(str::to_string).as_deref() {
                            Some("llm-pi-ai") => {
                                for k in ["apiKeyEnv", "baseURL", "models"].into_iter().chain(harness_fields("provider")) {
                                    set(entry, &["config".into(), "providers".into(), DEEPSEEK_HARNESS_PROVIDER_ID.into(), k.into()], None);
                                }
                                if entry.get("config").and_then(Value::as_object).is_none_or(|c| c.is_empty()) { remove_idx.push(i); }
                            }
                            Some("agent-default-model") if entry.pointer("/config/provider").and_then(Value::as_str) == Some(DEEPSEEK_HARNESS_PROVIDER_ID) => {
                                for k in ["provider", "model", "reasoningEffort"] { set(entry, &["config".into(), k.into()], None); }
                                if entry.get("config").and_then(Value::as_object).is_none_or(|c| c.is_empty()) { remove_idx.push(i); }
                            }
                            Some("subagent-model-selection-settings") => {
                                if let Some(a) = entry.pointer_mut("/config/allowedModels").and_then(Value::as_array_mut) {
                                    a.retain(|it| it.get("provider").and_then(Value::as_str) != Some(DEEPSEEK_HARNESS_PROVIDER_ID));
                                }
                                if entry.pointer("/config/allowedModels").and_then(Value::as_array).is_some_and(Vec::is_empty) {
                                    set(entry, &["config".into(), "allowedModels".into()], None);
                                }
                                if entry.get("config").and_then(Value::as_object).is_none_or(|c| c.is_empty() || (c.len() == 1 && c.contains_key("enabled"))) {
                                    remove_idx.push(i);
                                }
                            }
                            _ => {}
                        }
                    }
                    for &i in remove_idx.iter().rev() { seq.remove(i); }
                } else {
                    for k in ["apiKeyEnv", "baseURL", "models"].into_iter().chain(harness_fields("provider")) {
                        set(&mut value, &["llm-pi-ai".into(), "providers".into(), DEEPSEEK_HARNESS_PROVIDER_ID.into(), k.into()], None);
                    }
                    for k in ["provider", "model", "reasoningEffort"] { set(&mut value, &["agent-default-model".into(), k.into()], None); }
                }
            } else {
                set(&mut value, &["refs".into(), DEEPSEEK_HARNESS_CREDENTIAL.into()], None);
                set(&mut value, &[DEEPSEEK_HARNESS_CREDENTIAL.into()], None);
                if value.get("version") == Some(&json!(1)) { set(&mut value, &["version".into()], None); }
            }
            return Ok(value);
        }
        let rendered = render(path, &value)?;
        let stripped = restore_text(client, paths, path, &rendered, None)?;
        parse(path, stripped.as_deref())
    };
    if project(before)? != project(after)? {
        return Err(format!("The update unexpectedly changed custom configuration and was not written: {}", path_to_string(path)));
    }
    Ok(())
}

pub(crate) fn text(bytes: Option<&[u8]>) -> Result<Option<&str>, String> {
    bytes.map(|b| std::str::from_utf8(b).map_err(|_| "Configuration is not UTF-8 text".to_string())).transpose()
}

/// Parses JSON configuration, accepting JSON5 syntax (comments, trailing commas) as well.
/// Strict JSON is tried first to avoid json5's high memory usage on large files.
pub fn parse_json_or_json5(content: &str) -> Result<Value, String> {
    serde_json::from_str::<Value>(content).or_else(|_| json5::from_str::<Value>(content)).map_err(|e| e.to_string())
}

pub(crate) fn parse(path: &Path, content: Option<&str>) -> Result<Value, String> {
    let Some(content) = content else { return Ok(json!({})); };
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let result = match path.extension().and_then(|v| v.to_str()) {
        Some("toml") => toml::from_str::<toml::Value>(content).map_err(|e| e.to_string())
            .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
        Some("yaml" | "yml") => serde_norway::from_str::<Value>(content).map_err(|e| e.to_string()),
        _ => parse_json_or_json5(content),
    };
    let value = result.map_err(|_| format!(
        "Invalid {} configuration format. Restore it from a manual backup or repair it with the base configuration template",
        path_to_string(path)
    ))?;
    if !value.is_object() && !(is_allowed_array_path(path) && value.is_array()) {
        return Err(format!("{} configuration root must be an object", path_to_string(path)));
    }
    Ok(value)
}

pub(crate) fn render(path: &Path, value: &Value) -> Result<String, String> {
    match path.extension().and_then(|v| v.to_str()) {
        Some("toml") => toml::to_string_pretty(value).map_err(|e| e.to_string()),
        Some("yaml" | "yml") => serde_norway::to_string(value).map_err(|e| e.to_string()),
        _ => serde_json::to_string_pretty(value).map(|v| format!("{v}\n")).map_err(|e| e.to_string()),
    }
}

fn set(value: &mut Value, path: &[String], item: Option<&Value>) {
    if path.is_empty() { return; }
    if !value.is_object() { *value = json!({}); }
    let obj = value.as_object_mut().unwrap();
    if path.len() == 1 {
        if let Some(it) = item { obj.insert(path[0].clone(), it.clone()); } else { obj.remove(&path[0]); }
    } else if item.is_some() || obj.contains_key(&path[0]) {
        let child = obj.entry(path[0].clone()).or_insert_with(|| json!({}));
        set(child, &path[1..], item);
        if child.as_object().is_some_and(|v| v.is_empty()) { obj.remove(&path[0]); }
    }
}

fn special_keys(client: &str, path: &Path) -> Option<&'static [&'static str]> {
    match (client, path.file_name().and_then(|v| v.to_str()).unwrap_or_default()) {
        ("codex", "auth.json") => Some(&["auth_mode", "OPENAI_API_KEY", "tokens", "last_refresh"]),
        ("codex", CODEX_MODEL_CATALOG_FILE) => Some(&["models"]),
        ("pi", PI_AGENT_CONFIG_FILE) => Some(&["baseUrl", "apiKey"]),
        ("pi", PI_AGENT_SETTINGS_FILE) => Some(&["defaultProvider", "defaultModel"]),
        _ => None,
    }
}

fn restore_text(client: &str, paths: &[PathBuf], path: &Path, current: &str, target: Option<&str>) -> Result<Option<String>, String> {
    if let Some(keys) = special_keys(client, path) {
        let mut root = parse(path, Some(current))?;
        let target_val = parse(path, target)?;
        for k in keys { set(&mut root, &[(*k).to_string()], target_val.get(k)); }
        return if root.as_object().unwrap().is_empty() && target.is_none() { Ok(None) } else { render(path, &root).map(Some) };
    }
    if client == "stepcode" { return restore_stepcode_config(path, current, target); }
    if client == "claude-desktop" && paths.get(3).is_some_and(|p| p == path) {
        let mut root = parse(path, Some(current))?;
        let target_val = parse(path, target)?;
        for k in ["appliedId", "hybridPointer"] { set(&mut root, &[k.into()], target_val.get(k)); }
        let mut entries = root.get("entries").and_then(Value::as_array).cloned().unwrap_or_default();
        let orig = target_val.get("entries").and_then(Value::as_array)
            .and_then(|es| es.iter().find(|e| e.get("id").and_then(Value::as_str) == Some(CLAUDE_DESKTOP_PROFILE_ID)));
        let mut managed = entries.iter().find(|e| e.get("id").and_then(Value::as_str) == Some(CLAUDE_DESKTOP_PROFILE_ID))
            .cloned().unwrap_or_else(|| json!({}));
        entries.retain(|e| e.get("id").and_then(Value::as_str) != Some(CLAUDE_DESKTOP_PROFILE_ID));
        for k in ["id", "name"] { set(&mut managed, &[k.into()], orig.and_then(|v| v.get(k))); }
        if managed.as_object().is_some_and(|o| !o.is_empty()) {
            managed["id"] = json!(CLAUDE_DESKTOP_PROFILE_ID);
            entries.push(managed);
        }
        if entries.is_empty() { root.as_object_mut().unwrap().remove("entries"); }
        else { root["entries"] = Value::Array(entries); }
        return render(path, &root).map(Some);
    }
    let parsed = AgentClient::parse(client)?;
    let base_paths = if parsed == AgentClient::Codex { &paths[..1] } else { paths };
    if parsed == AgentClient::Codex && base_paths.first().is_some_and(|c| c == path) {
        return build_restored_codex_agent_config_with_policy(Some(current), target, false);
    }
    build_agent_session_restored_bytes(parsed, base_paths, path, Some(current.as_bytes()), target.map(str::as_bytes))?
        .map(|v| String::from_utf8(v).map_err(|e| e.to_string())).transpose()
}
