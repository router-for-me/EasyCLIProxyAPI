//! Antigravity CPA bridge manager for EasyCLIProxyAPI.
//!
//! Enables Antigravity Desktop to consume CPA API (and custom OpenAI-compatible
//! endpoints) via an isolated Antigravity CPA copy that never touches the original
//! Antigravity installation or its credential storage.

mod asar;
mod binary_patch;
mod builder;
mod history_sync;
mod js_patch;
mod wire;

use ecpa_core::core_config::resolve_agent_api_key;
use ecpa_core::{core_base_dir, open_directory_in_file_manager, write_bytes_atomically, GuiConfigFile, GuiConfigState};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static BRIDGE_CONFIG_LOCK: Mutex<()> = Mutex::new(());
static BRIDGE_BUILD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const BRIDGE_DIR_NAME: &str = "antigravity-bridge";
const BRIDGE_CONFIG_FILE: &str = "config.json";
const BRIDGE_RUNTIME_CONFIG_FILE: &str = "bridge-config.json";
const BRIDGE_DIAGNOSTICS_DIR: &str = "diagnostics";
const BRIDGE_CACHE_DIR: &str = "cache";
const BRIDGE_PROFILE_DIR: &str = "profile";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredModelConnection {
    pub id: String,
    #[serde(default = "default_source")]
    pub source: String, // "cpa" | "custom"
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default)]
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default = "default_wire_mode")]
    pub wire_mode: String, // "auto" | "chat_completions" | "responses"
    #[serde(default = "default_context_tokens")]
    pub context_tokens: u32,
    #[serde(default = "default_reasoning_efforts")]
    pub reasoning_efforts: Vec<String>,
    #[serde(default = "default_true")]
    pub supports_images: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_source() -> String {
    "cpa".to_string()
}

fn default_wire_mode() -> String {
    "auto".to_string()
}

fn default_context_tokens() -> u32 {
    wire::DEFAULT_CONTEXT_TOKENS
}

fn default_reasoning_efforts() -> Vec<String> {
    wire::default_reasoning_efforts()
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AntigravityBridgeConfig {
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub electron_archive_path: Option<String>,
    #[serde(default = "default_true")]
    pub share_gemini_config: bool,
    #[serde(default)]
    pub sync_conversation_history: bool,
    #[serde(default)]
    pub default_cpa_api_key: Option<String>,
    #[serde(default)]
    pub connections: Vec<StoredModelConnection>,
}

impl Default for AntigravityBridgeConfig {
    fn default() -> Self {
        Self {
            source_path: None,
            output_dir: None,
            electron_archive_path: None,
            share_gemini_config: true,
            sync_conversation_history: false,
            default_cpa_api_key: None,
            connections: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedConnection {
    pub id: String,
    pub source: String,
    pub model: String,
    pub display_name: Option<String>,
    pub base_url: String,
    pub api_key: String,
    pub wire_mode: String,
    pub context_tokens: u32,
    pub reasoning_efforts: Vec<String>,
    pub supports_images: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicModelConnection {
    pub id: String,
    pub source: String,
    pub model: String,
    pub display_name: Option<String>,
    pub base_url: String,
    pub has_api_key: bool,
    pub wire_mode: String,
    pub context_tokens: u32,
    pub reasoning_efforts: Vec<String>,
    pub default_reasoning_efforts: Vec<String>,
    pub supports_images: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CpaApiKeyOption {
    pub key: String,
    pub masked: String,
    pub remark: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CpaEndpointSummary {
    pub base_url: String,
    pub port: u16,
    pub selected_api_key: String,
    pub available_keys: Vec<CpaApiKeyOption>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AntigravityBridgeStatus {
    pub platform_supported: bool,
    pub supported_versions: Vec<String>,
    pub bridge_root_dir: String,
    pub bridge_config_path: String,
    pub diagnostics_dir: String,
    pub profile_dir: String,
    pub share_gemini_config: bool,
    pub sync_conversation_history: bool,
    pub original_running: bool,
    pub local_history: history_sync::LocalHistorySummary,
    pub source: builder::SourceInspection,
    pub electron: builder::ElectronCacheStatus,
    pub copy: builder::BuiltCopyStatus,
    pub cpa: CpaEndpointSummary,
    pub connections: Vec<PublicModelConnection>,
    pub diagnostics: wire::DiagnosticsSnapshot,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MergeHistoryResponse {
    pub merged_conversations: usize,
    pub skipped_existing: usize,
    pub copied_files: usize,
    pub status: AntigravityBridgeStatus,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveBridgeSettingsInput {
    pub source_path: Option<String>,
    pub output_dir: Option<String>,
    pub electron_archive_path: Option<String>,
    pub share_gemini_config: Option<bool>,
    pub sync_conversation_history: Option<bool>,
    pub default_cpa_api_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscoverModelsInput {
    pub source: String, // "cpa" | "custom"
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub cpa_api_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AddModelEntryInput {
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub reasoning_efforts: Vec<String>,
    #[serde(default)]
    pub context_tokens: Option<u32>,
    #[serde(default)]
    pub wire_mode: Option<String>,
    #[serde(default)]
    pub supports_images: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AddModelsInput {
    pub source: String, // "cpa" | "custom"
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub models: Vec<AddModelEntryInput>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateModelInput {
    pub id: String,
    pub display_name: Option<String>,
    pub context_tokens: Option<u32>,
    pub reasoning_efforts: Option<Vec<String>>,
    pub wire_mode: Option<String>,
    pub supports_images: Option<bool>,
    pub enabled: Option<bool>,
}

fn bridge_root_dir() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join(BRIDGE_DIR_NAME))
}

fn config_file_path(root: &Path) -> PathBuf {
    root.join(BRIDGE_CONFIG_FILE)
}

fn bridge_config_file_path(root: &Path) -> PathBuf {
    root.join(BRIDGE_RUNTIME_CONFIG_FILE)
}

fn diagnostics_dir_path(root: &Path) -> PathBuf {
    root.join(BRIDGE_DIAGNOSTICS_DIR)
}

fn cache_dir_path(root: &Path) -> PathBuf {
    root.join(BRIDGE_CACHE_DIR)
}

fn profile_dir_path(root: &Path) -> PathBuf {
    root.join(BRIDGE_PROFILE_DIR)
}

fn read_bridge_config_at(root: &Path) -> Result<AntigravityBridgeConfig, String> {
    let path = config_file_path(root);
    if !path.is_file() {
        return Ok(AntigravityBridgeConfig::default());
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read Antigravity CPA config: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(AntigravityBridgeConfig::default());
    }
    serde_json::from_str::<AntigravityBridgeConfig>(&raw)
        .map_err(|e| format!("Corrupt Antigravity CPA config: {e}"))
}

fn write_bridge_config_at(root: &Path, config: &AntigravityBridgeConfig) -> Result<(), String> {
    let path = config_file_path(root);
    let bytes = serde_json::to_vec_pretty(config)
        .map_err(|e| format!("Failed to serialize Antigravity CPA config: {e}"))?;
    write_bytes_atomically(&path, &bytes)
}

fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 6 {
        return "*".repeat(chars.len().max(4));
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 3..].iter().collect();
    format!("{head}***{tail}")
}

fn cpa_summary_from_gui(gui: &GuiConfigFile, selected_override: Option<&str>) -> CpaEndpointSummary {
    let port = if gui.port == 0 { 8317 } else { gui.port };
    let base_url = format!("http://127.0.0.1:{port}/v1");
    let selected_api_key = resolve_agent_api_key(gui, selected_override).to_string();
    let mut available_keys = Vec::new();
    for entry in &gui.api_keys {
        let key = entry.key.trim();
        if key.is_empty() {
            continue;
        }
        available_keys.push(CpaApiKeyOption {
            key: key.to_string(),
            masked: mask_secret(key),
            remark: entry.remark.trim().to_string(),
        });
    }
    if available_keys.is_empty() {
        available_keys.push(CpaApiKeyOption {
            key: selected_api_key.clone(),
            masked: mask_secret(&selected_api_key),
            remark: "Default".to_string(),
        });
    }
    CpaEndpointSummary {
        base_url,
        port,
        selected_api_key,
        available_keys,
    }
}

fn resolve_connections(
    config: &AntigravityBridgeConfig,
    cpa: &CpaEndpointSummary,
) -> Vec<ResolvedConnection> {
    config
        .connections
        .iter()
        .map(|row| {
            let is_cpa = row.source == "cpa";
            let base_url = if is_cpa {
                cpa.base_url.clone()
            } else {
                row.base_url.clone()
            };
            let api_key = if is_cpa {
                cpa.selected_api_key.clone()
            } else {
                row.api_key.clone().unwrap_or_default()
            };
            ResolvedConnection {
                id: row.id.clone(),
                source: row.source.clone(),
                model: row.model.clone(),
                display_name: row.display_name.clone(),
                base_url,
                api_key,
                wire_mode: normalize_wire_mode(&row.wire_mode),
                context_tokens: row.context_tokens,
                reasoning_efforts: row.reasoning_efforts.clone(),
                supports_images: row.supports_images,
                enabled: row.enabled,
            }
        })
        .collect()
}

fn to_public_connection(resolved: &ResolvedConnection) -> PublicModelConnection {
    PublicModelConnection {
        id: resolved.id.clone(),
        source: resolved.source.clone(),
        model: resolved.model.clone(),
        display_name: resolved.display_name.clone(),
        base_url: resolved.base_url.clone(),
        has_api_key: !resolved.api_key.trim().is_empty(),
        wire_mode: resolved.wire_mode.clone(),
        context_tokens: resolved.context_tokens,
        reasoning_efforts: resolved.reasoning_efforts.clone(),
        default_reasoning_efforts: wire::known_reasoning_efforts(&resolved.model),
        supports_images: resolved.supports_images,
        enabled: resolved.enabled,
    }
}

fn normalize_wire_mode(raw: &str) -> String {
    match raw.trim() {
        "chat_completions" => "chat_completions".to_string(),
        "responses" => "responses".to_string(),
        _ => "auto".to_string(),
    }
}

fn sync_bridge_config_at(
    root: &Path,
    config: &AntigravityBridgeConfig,
    cpa: &CpaEndpointSummary,
) -> Result<Vec<ResolvedConnection>, String> {
    let resolved = resolve_connections(config, cpa);
    let diag_dir = diagnostics_dir_path(root);
    fs::create_dir_all(&diag_dir)
        .map_err(|e| format!("Failed to create diagnostics directory: {e}"))?;
    let payload = json!({
        "updatedAt": chrono::Utc::now().to_rfc3339(),
        "shareGeminiConfig": config.share_gemini_config,
        "syncConversationHistory": config.sync_conversation_history,
        "diagnosticsDir": diag_dir.to_string_lossy(),
        "connections": resolved.iter().map(|c| json!({
            "id": c.id,
            "source": c.source,
            "model": c.model,
            "displayName": c.display_name,
            "baseUrl": c.base_url,
            "apiKey": c.api_key,
            "wireMode": c.wire_mode,
            "contextTokens": c.context_tokens,
            "reasoningEfforts": c.reasoning_efforts,
            "supportsImages": c.supports_images,
            "enabled": c.enabled,
        })).collect::<Vec<_>>(),
    });
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|e| format!("Failed to serialize bridge-config.json: {e}"))?;
    let bridge_path = bridge_config_file_path(root);
    write_bytes_atomically(&bridge_path, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&bridge_path, fs::Permissions::from_mode(0o600));
    }
    Ok(resolved)
}

fn effective_source_path(config: &AntigravityBridgeConfig) -> PathBuf {
    config
        .source_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(builder::default_source_path)
}

fn effective_output_dir(root: &Path, _config: &AntigravityBridgeConfig) -> PathBuf {
    builder::default_output_dir(root)
}

fn effective_electron_override(config: &AntigravityBridgeConfig) -> Option<PathBuf> {
    config
        .electron_archive_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn read_gui_snapshot(gui_state: &ecpa_core::runtime::State<'_, GuiConfigState>) -> Result<GuiConfigFile, String> {
    gui_state.snapshot()
}

fn history_dirs_for(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    let home = ecpa_core::runtime::resolve_home_dir()
        .map_err(|_| "Unable to determine user home directory for history sync".to_string())?;
    let copy_app_dir = profile_dir_path(root)
        .join("gemini")
        .join("ecpa-antigravity");
    let original_app_dir = home.join(".gemini").join("antigravity");
    Ok((copy_app_dir, original_app_dir))
}

fn apply_history_mode_if_idle(
    root: &Path,
    config: &AntigravityBridgeConfig,
) -> Result<bool, String> {
    let output_dir = effective_output_dir(root, config);
    if builder::inspect_built_copy(&output_dir).running {
        return Ok(false);
    }
    let (copy_app_dir, original_app_dir) = history_dirs_for(root)?;
    history_sync::apply_history_mode(
        &copy_app_dir,
        &original_app_dir,
        config.sync_conversation_history,
    )?;
    Ok(true)
}

fn build_status_snapshot(
    root: &Path,
    config: &AntigravityBridgeConfig,
    gui: &GuiConfigFile,
) -> Result<AntigravityBridgeStatus, String> {
    let cpa = cpa_summary_from_gui(gui, config.default_cpa_api_key.as_deref());
    let resolved = sync_bridge_config_at(root, config, &cpa)?;
    let source_path = effective_source_path(config);
    let output_dir = effective_output_dir(root, config);
    let cache_dir = cache_dir_path(root);
    let diag_dir = diagnostics_dir_path(root);
    let electron_override = effective_electron_override(config);

    let source = builder::inspect_source(&source_path);
    let electron = builder::inspect_electron_cache(&cache_dir, electron_override.as_deref());
    let copy = builder::inspect_built_copy(&output_dir);
    let diagnostics = wire::read_diagnostics(&diag_dir, &resolved);
    let local_history = history_dirs_for(root)
        .map(|(copy_app_dir, original_app_dir)| {
            history_sync::inspect_local_history(&copy_app_dir, &original_app_dir)
        })
        .unwrap_or_default();

    Ok(AntigravityBridgeStatus {
        platform_supported: builder::platform_supported(),
        supported_versions: binary_patch::SUPPORTED_VERSIONS
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        bridge_root_dir: root.to_string_lossy().into_owned(),
        bridge_config_path: bridge_config_file_path(root).to_string_lossy().into_owned(),
        diagnostics_dir: diag_dir.to_string_lossy().into_owned(),
        profile_dir: profile_dir_path(root).to_string_lossy().into_owned(),
        share_gemini_config: config.share_gemini_config,
        sync_conversation_history: config.sync_conversation_history,
        original_running: history_sync::is_original_antigravity_running(),
        local_history,
        source,
        electron,
        copy,
        cpa,
        connections: resolved.iter().map(to_public_connection).collect(),
        diagnostics,
    })
}

fn mirror_prefix_for_gui(gui: &GuiConfigFile) -> Option<String> {
    if !gui.active_custom_download_mirror.trim().is_empty() {
        return Some(gui.active_custom_download_mirror.trim().to_string());
    }
    gui.download_source
        .github_proxy_prefix()
        .map(str::to_string)
}

// ---------- RPC Commands ----------

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_get_status(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<AntigravityBridgeStatus, String> {
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let config = read_bridge_config_at(&root)?;
    let gui = read_gui_snapshot(&gui_state)?;
    build_status_snapshot(&root, &config, &gui)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_save_settings(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    settings: SaveBridgeSettingsInput,
) -> Result<AntigravityBridgeStatus, String> {
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let mut config = read_bridge_config_at(&root)?;

    if let Some(source_path) = settings.source_path {
        let trimmed = source_path.trim().to_string();
        config.source_path = if trimmed.is_empty() { None } else { Some(trimmed) };
    }
    if let Some(output_dir) = settings.output_dir {
        let trimmed = output_dir.trim().to_string();
        config.output_dir = if trimmed.is_empty() { None } else { Some(trimmed) };
    }
    if let Some(electron_path) = settings.electron_archive_path {
        let trimmed = electron_path.trim().to_string();
        config.electron_archive_path = if trimmed.is_empty() { None } else { Some(trimmed) };
    }
    if let Some(share) = settings.share_gemini_config {
        config.share_gemini_config = share;
    }
    let history_changed = if let Some(sync_history) = settings.sync_conversation_history {
        let changed = config.sync_conversation_history != sync_history;
        config.sync_conversation_history = sync_history;
        changed
    } else {
        false
    };
    if let Some(cpa_key) = settings.default_cpa_api_key {
        let trimmed = cpa_key.trim().to_string();
        config.default_cpa_api_key = if trimmed.is_empty() { None } else { Some(trimmed) };
    }

    if history_changed {
        apply_history_mode_if_idle(&root, &config)?;
    }

    write_bridge_config_at(&root, &config)?;
    let gui = read_gui_snapshot(&gui_state)?;
    build_status_snapshot(&root, &config, &gui)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn antigravity_bridge_discover_models(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    input: DiscoverModelsInput,
) -> Result<Vec<wire::DiscoveredModel>, String> {
    let (base_url, api_key) = if input.source == "cpa" {
        let gui = read_gui_snapshot(&gui_state)?;
        let root = bridge_root_dir()?;
        let config = read_bridge_config_at(&root)?;
        let selected_key = input
            .cpa_api_key
            .as_deref()
            .or(config.default_cpa_api_key.as_deref());
        let summary = cpa_summary_from_gui(&gui, selected_key);
        (summary.base_url, Some(summary.selected_api_key))
    } else {
        let raw_url = input
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Base URL is required for custom endpoints".to_string())?;
        (
            wire::normalize_base_url(raw_url)?,
            input
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        )
    };
    wire::discover_models(&base_url, api_key.as_deref()).await
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_add_models(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    input: AddModelsInput,
) -> Result<AntigravityBridgeStatus, String> {
    if input.models.is_empty() {
        return Err("Please select at least one model to add.".to_string());
    }
    let is_cpa = input.source != "custom";
    let normalized_base = if is_cpa {
        String::new()
    } else {
        let raw = input
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Base URL is required for custom endpoints".to_string())?;
        wire::normalize_base_url(raw)?
    };
    let custom_key = if is_cpa {
        None
    } else {
        input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let mut config = read_bridge_config_at(&root)?;

    let mut dedup: HashMap<String, AddModelEntryInput> = HashMap::new();
    for entry in input.models {
        let trimmed = entry.id.trim().to_string();
        if !trimmed.is_empty() {
            dedup.insert(trimmed, entry);
        }
    }

    for (model_id, details) in dedup {
        let source_str = if is_cpa { "cpa" } else { "custom" };
        let existing = config.connections.iter_mut().find(|item| {
            item.source == source_str
                && item.model == model_id
                && (is_cpa || item.base_url == normalized_base)
        });
        let efforts = wire::normalize_reasoning_efforts(&details.reasoning_efforts);
        let ctx = details
            .context_tokens
            .and_then(|v| wire::validate_context_tokens(v).ok());
        if let Some(row) = existing {
            if let Some(c) = ctx {
                if row.context_tokens == wire::DEFAULT_CONTEXT_TOKENS {
                    row.context_tokens = c;
                }
            }
            if !efforts.is_empty() {
                row.reasoning_efforts = efforts;
            }
            if let Some(name) = details.display_name {
                let t = name.trim().to_string();
                row.display_name = if t.is_empty() { None } else { Some(t) };
            }
            if let Some(mode) = details.wire_mode {
                row.wire_mode = normalize_wire_mode(&mode);
            }
            if let Some(img) = details.supports_images {
                row.supports_images = img;
            }
            if !is_cpa && custom_key.is_some() {
                row.api_key = custom_key.clone();
            }
            row.enabled = true;
        } else {
            let initial_efforts = if !efforts.is_empty() {
                efforts
            } else {
                wire::default_reasoning_efforts()
            };
            config.connections.push(StoredModelConnection {
                id: uuid::Uuid::new_v4().to_string(),
                source: source_str.to_string(),
                model: model_id,
                display_name: details
                    .display_name
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                base_url: normalized_base.clone(),
                api_key: custom_key.clone(),
                wire_mode: details
                    .wire_mode
                    .as_deref()
                    .map(normalize_wire_mode)
                    .unwrap_or_else(default_wire_mode),
                context_tokens: ctx.unwrap_or(wire::DEFAULT_CONTEXT_TOKENS),
                reasoning_efforts: initial_efforts,
                supports_images: details.supports_images.unwrap_or(true),
                enabled: true,
            });
        }
    }

    write_bridge_config_at(&root, &config)?;
    let gui = read_gui_snapshot(&gui_state)?;
    build_status_snapshot(&root, &config, &gui)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_update_model(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    input: UpdateModelInput,
) -> Result<AntigravityBridgeStatus, String> {
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let mut config = read_bridge_config_at(&root)?;
    let row = config
        .connections
        .iter_mut()
        .find(|item| item.id == input.id)
        .ok_or_else(|| "Model connection not found.".to_string())?;

    if let Some(ctx) = input.context_tokens {
        row.context_tokens = wire::validate_context_tokens(ctx)?;
    }
    if let Some(efforts) = input.reasoning_efforts {
        row.reasoning_efforts = wire::normalize_reasoning_efforts(&efforts);
    }
    if let Some(mode) = input.wire_mode {
        row.wire_mode = normalize_wire_mode(&mode);
    }
    if let Some(img) = input.supports_images {
        row.supports_images = img;
    }
    if let Some(enabled) = input.enabled {
        row.enabled = enabled;
    }
    if let Some(name) = input.display_name {
        let t = name.trim().to_string();
        row.display_name = if t.is_empty() { None } else { Some(t) };
    }

    write_bridge_config_at(&root, &config)?;
    let gui = read_gui_snapshot(&gui_state)?;
    build_status_snapshot(&root, &config, &gui)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_remove_model(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    id: String,
) -> Result<AntigravityBridgeStatus, String> {
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let mut config = read_bridge_config_at(&root)?;
    config.connections.retain(|item| item.id != id);
    write_bridge_config_at(&root, &config)?;
    let gui = read_gui_snapshot(&gui_state)?;
    build_status_snapshot(&root, &config, &gui)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn antigravity_bridge_test_model(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    id: String,
    mode: String,
) -> Result<wire::ModelTestResult, String> {
    let resolved = {
        let _guard = BRIDGE_CONFIG_LOCK
            .lock()
            .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
        let root = bridge_root_dir()?;
        let config = read_bridge_config_at(&root)?;
        let gui = read_gui_snapshot(&gui_state)?;
        let cpa = cpa_summary_from_gui(&gui, config.default_cpa_api_key.as_deref());
        resolve_connections(&config, &cpa)
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| "Model connection not found.".to_string())?
    };

    if mode == "tools" {
        wire::test_connection_tools(
            &resolved.base_url,
            &resolved.api_key,
            &resolved.model,
            &resolved.wire_mode,
        )
        .await
    } else {
        wire::test_connection_chat(
            &resolved.base_url,
            &resolved.api_key,
            &resolved.model,
            &resolved.wire_mode,
        )
        .await
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn antigravity_bridge_download_electron(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<AntigravityBridgeStatus, String> {
    let _build_guard = BRIDGE_BUILD_LOCK.lock().await;
    let root = bridge_root_dir()?;
    let cache_dir = cache_dir_path(&root);
    let mirror = {
        let gui = read_gui_snapshot(&gui_state)?;
        mirror_prefix_for_gui(&gui)
    };
    builder::download_electron_runtime(&cache_dir, mirror.as_deref()).await?;
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let config = read_bridge_config_at(&root)?;
    let gui = read_gui_snapshot(&gui_state)?;
    build_status_snapshot(&root, &config, &gui)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn antigravity_bridge_build_copy(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<AntigravityBridgeStatus, String> {
    if !builder::platform_supported() {
        return Err("Antigravity CPA copy building is currently supported on Windows x64 and macOS Apple Silicon.".to_string());
    }
    let _build_guard = BRIDGE_BUILD_LOCK.lock().await;
    let (
        root,
        source_path,
        output_dir,
        cache_dir,
        electron_override,
        mirror,
        bridge_cfg,
        diag_dir,
        profile_dir,
    ) = {
        let _guard = BRIDGE_CONFIG_LOCK
            .lock()
            .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
        let root = bridge_root_dir()?;
        let config = read_bridge_config_at(&root)?;
        let gui = read_gui_snapshot(&gui_state)?;
        let cpa = cpa_summary_from_gui(&gui, config.default_cpa_api_key.as_deref());
        sync_bridge_config_at(&root, &config, &cpa)?;

        let source_path = effective_source_path(&config);
        let output_dir = effective_output_dir(&root, &config);
        if builder::inspect_built_copy(&output_dir).running {
            return Err("Please close Antigravity CPA before rebuilding its copy.".to_string());
        }
        let cache_dir = cache_dir_path(&root);
        let electron_override = effective_electron_override(&config);
        let mirror = mirror_prefix_for_gui(&gui);
        (
            root.clone(),
            source_path,
            output_dir,
            cache_dir,
            electron_override,
            mirror,
            bridge_config_file_path(&root),
            diagnostics_dir_path(&root),
            profile_dir_path(&root),
        )
    };

    let mut electron_status =
        builder::inspect_electron_cache(&cache_dir, electron_override.as_deref());
    if !electron_status.verified {
        if electron_override.is_some() && electron_status.archive_exists {
            return Err(electron_status.error.unwrap_or_else(|| {
                "Selected local Electron archive failed verification.".to_string()
            }));
        }
        builder::download_electron_runtime(&cache_dir, mirror.as_deref()).await?;
        electron_status = builder::inspect_electron_cache(&cache_dir, None);
        if !electron_status.verified {
            return Err(electron_status.error.unwrap_or_else(|| {
                "Electron runtime verification failed after download.".to_string()
            }));
        }
    }
    let electron_archive = PathBuf::from(electron_status.archive_path);
    let electron_checksums = PathBuf::from(electron_status.checksums_path);

    tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "windows")]
        {
            builder::build_isolated_windows_copy(&builder::BuildIsolatedCopyArgs {
                source_dir: &source_path,
                electron_archive: &electron_archive,
                electron_checksums: &electron_checksums,
                output_dir: &output_dir,
                bridge_config_path: &bridge_cfg,
                diagnostics_dir: &diag_dir,
                profile_dir: &profile_dir,
                skip_strict_source_hashes: false,
                skip_binary_patch: false,
                skip_codesign: false,
            })?;
            Ok::<(), String>(())
        }
        #[cfg(target_os = "macos")]
        {
            builder::build_isolated_macos_copy(&builder::BuildIsolatedCopyArgs {
                source_dir: &source_path,
                electron_archive: &electron_archive,
                electron_checksums: &electron_checksums,
                output_dir: &output_dir,
                bridge_config_path: &bridge_cfg,
                diagnostics_dir: &diag_dir,
                profile_dir: &profile_dir,
                skip_strict_source_hashes: false,
                skip_binary_patch: false,
                skip_codesign: false,
            })?;
            Ok::<(), String>(())
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let _ = (
                source_path,
                electron_archive,
                electron_checksums,
                output_dir,
                bridge_cfg,
                diag_dir,
                profile_dir,
            );
            Err("Antigravity CPA copy building is only supported on Windows x64 and macOS Apple Silicon.".to_string())
        }
    })
    .await
    .map_err(|e| format!("Antigravity CPA build worker panicked: {e}"))??;

    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let config = read_bridge_config_at(&root)?;
    let gui = read_gui_snapshot(&gui_state)?;
    build_status_snapshot(&root, &config, &gui)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_remove_copy(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<AntigravityBridgeStatus, String> {
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let config = read_bridge_config_at(&root)?;
    let output_dir = effective_output_dir(&root, &config);
    builder::remove_isolated_copy(&output_dir)?;
    let gui = read_gui_snapshot(&gui_state)?;
    build_status_snapshot(&root, &config, &gui)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_launch_copy(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<AntigravityBridgeStatus, String> {
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let config = read_bridge_config_at(&root)?;
    let gui = read_gui_snapshot(&gui_state)?;
    let cpa = cpa_summary_from_gui(&gui, config.default_cpa_api_key.as_deref());
    sync_bridge_config_at(&root, &config, &cpa)?;
    apply_history_mode_if_idle(&root, &config)?;
    let output_dir = effective_output_dir(&root, &config);
    builder::launch_isolated_copy(&output_dir)?;
    build_status_snapshot(&root, &config, &gui)
}

#[cfg(target_os = "macos")]
fn reveal_in_macos_finder(path: &Path) -> Result<(), String> {
    std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to reveal '{}' in Finder: {e}", path.display()))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_open_directory(target: String) -> Result<(), String> {
    let root = bridge_root_dir()?;
    let config = read_bridge_config_at(&root)?;
    let path = match target.as_str() {
        "copy" => effective_output_dir(&root, &config),
        "diagnostics" => diagnostics_dir_path(&root),
        "cache" => cache_dir_path(&root),
        "profile" => profile_dir_path(&root),
        _ => root,
    };
    #[cfg(target_os = "macos")]
    if target == "copy" {
        if path.exists() {
            return reveal_in_macos_finder(&path);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to prepare directory '{}': {e}", parent.display()))?;
            return open_directory_in_file_manager(parent);
        }
    }
    fs::create_dir_all(&path)
        .map_err(|e| format!("Failed to prepare directory '{}': {e}", path.display()))?;
    open_directory_in_file_manager(&path)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_merge_history_to_original(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<MergeHistoryResponse, String> {
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let config = read_bridge_config_at(&root)?;
    let output_dir = effective_output_dir(&root, &config);
    if builder::inspect_built_copy(&output_dir).running {
        return Err("请先关闭 Antigravity CPA 再合并会话数据。".to_string());
    }
    if history_sync::is_original_antigravity_running() {
        return Err("请先关闭原版 Antigravity 再合并会话数据。".to_string());
    }
    let (copy_app_dir, original_app_dir) = history_dirs_for(&root)?;
    let merged = history_sync::merge_local_history_to_original(&copy_app_dir, &original_app_dir)?;
    let gui = read_gui_snapshot(&gui_state)?;
    let status = build_status_snapshot(&root, &config, &gui)?;
    Ok(MergeHistoryResponse {
        merged_conversations: merged.merged_conversations,
        skipped_existing: merged.skipped_existing,
        copied_files: merged.copied_files,
        status,
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_get_diagnostics(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<wire::DiagnosticsSnapshot, String> {
    let _guard = BRIDGE_CONFIG_LOCK
        .lock()
        .map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let config = read_bridge_config_at(&root)?;
    let gui = read_gui_snapshot(&gui_state)?;
    let cpa = cpa_summary_from_gui(&gui, config.default_cpa_api_key.as_deref());
    let resolved = resolve_connections(&config, &cpa);
    Ok(wire::read_diagnostics(&diagnostics_dir_path(&root), &resolved))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_bridge_sync_in_temp_dir() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-bridge-config");
        let mut cfg = AntigravityBridgeConfig::default();
        cfg.connections.push(StoredModelConnection {
            id: "test-conn-1".to_string(),
            source: "cpa".to_string(),
            model: "claude-opus-4-6".to_string(),
            display_name: Some("Claude Opus 4.6".to_string()),
            base_url: String::new(),
            api_key: None,
            wire_mode: "chat_completions".to_string(),
            context_tokens: 512_000,
            reasoning_efforts: vec!["low".to_string(), "high".to_string()],
            supports_images: true,
            enabled: true,
        });
        write_bridge_config_at(&root, &cfg).unwrap();
        let reloaded = read_bridge_config_at(&root).unwrap();
        assert_eq!(reloaded.connections.len(), 1);
        assert_eq!(reloaded.connections[0].model, "claude-opus-4-6");

        let cpa = CpaEndpointSummary {
            base_url: "http://127.0.0.1:8317/v1".to_string(),
            port: 8317,
            selected_api_key: "sk-cpa-secret".to_string(),
            available_keys: vec![],
        };
        let resolved = sync_bridge_config_at(&root, &reloaded, &cpa).unwrap();
        assert_eq!(resolved[0].base_url, "http://127.0.0.1:8317/v1");
        assert_eq!(resolved[0].api_key, "sk-cpa-secret");

        let bridge_raw = fs::read_to_string(bridge_config_file_path(&root)).unwrap();
        let bridge_json: serde_json::Value = serde_json::from_str(&bridge_raw).unwrap();
        assert_eq!(
            bridge_json["connections"][0]["baseUrl"].as_str(),
            Some("http://127.0.0.1:8317/v1")
        );
        assert_eq!(
            bridge_json["connections"][0]["apiKey"].as_str(),
            Some("sk-cpa-secret")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stored_connection_defaults_enable_images_and_low_through_max_efforts() {
        let minimal: StoredModelConnection = serde_json::from_value(json!({
            "id": "conn-default",
            "model": "xiaoyiwork/GLM_5.3_FLASH_VE"
        }))
        .unwrap();
        assert!(minimal.supports_images);
        assert_eq!(
            minimal.reasoning_efforts,
            vec!["low", "medium", "high", "xhigh", "max"]
        );

        let explicit_off: StoredModelConnection = serde_json::from_value(json!({
            "id": "conn-off",
            "model": "xiaoyiwork/GLM_5.3_FLASH_VE",
            "supportsImages": false,
            "reasoningEfforts": []
        }))
        .unwrap();
        assert!(!explicit_off.supports_images);
        assert!(explicit_off.reasoning_efforts.is_empty());
    }
}
