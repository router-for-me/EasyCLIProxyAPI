//! Antigravity CPA bridge manager for EasyCLIProxyAPI.
//!
//! Enables Antigravity Desktop to consume CPA API and custom OpenAI-compatible endpoints
//! via an isolated copy that never touches original Antigravity or its credentials.

mod asar;
mod binary_patch;
mod builder;
mod history_sync;
mod js_patch;
mod wire;

use ecpa_core::core_config::resolve_agent_api_key;
use ecpa_core::{core_base_dir, open_directory_in_file_manager, write_bytes_atomically, GuiConfigFile, GuiConfigState};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Display;
use std::fs;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

static BRIDGE_CONFIG_LOCK: Mutex<()> = Mutex::new(());
static BRIDGE_BUILD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static LAST_SYNCED_BRIDGE_CONFIG: LazyLock<Mutex<HashMap<PathBuf, BridgeRuntimeBody>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) trait StrErr<T> {
    fn ctx(self, msg: &str) -> Result<T, String>;
    fn path_ctx(self, action: &str, path: &Path) -> Result<T, String>;
}

impl<T, E: Display> StrErr<T> for Result<T, E> {
    fn ctx(self, msg: &str) -> Result<T, String> { self.map_err(|e| format!("{msg}: {e}")) }
    fn path_ctx(self, action: &str, path: &Path) -> Result<T, String> {
        self.map_err(|e| format!("Failed to {action} '{}': {e}", path.display()))
    }
}

fn default_source() -> String { "cpa".into() }
fn default_wire_mode() -> String { "auto".into() }
fn default_context_tokens() -> u32 { wire::DEFAULT_CONTEXT_TOKENS }
fn default_reasoning_efforts() -> Vec<String> { wire::default_reasoning_efforts() }
fn default_true() -> bool { true }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectionCore {
    pub id: String,
    #[serde(default = "default_source")]
    pub source: String,
    pub model: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub base_url: String,
    #[serde(default = "default_wire_mode")]
    pub wire_mode: String,
    #[serde(default = "default_context_tokens")]
    pub context_tokens: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator_context_tokens: Option<u32>,
    #[serde(default)]
    pub orchestrator_only: bool,
    #[serde(default = "default_reasoning_efforts")]
    pub reasoning_efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts_override: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub supports_images: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredModelConnection {
    #[serde(flatten)]
    pub core: ConnectionCore,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
}
impl Deref for StoredModelConnection { type Target = ConnectionCore; fn deref(&self) -> &ConnectionCore { &self.core } }
impl DerefMut for StoredModelConnection { fn deref_mut(&mut self) -> &mut ConnectionCore { &mut self.core } }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResolvedConnection {
    #[serde(flatten)]
    pub core: ConnectionCore,
    pub api_key: String,
}
impl Deref for ResolvedConnection { type Target = ConnectionCore; fn deref(&self) -> &ConnectionCore { &self.core } }

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicModelConnection {
    #[serde(flatten)]
    pub core: ConnectionCore,
    pub has_api_key: bool,
    pub default_reasoning_efforts: Vec<String>,
    pub effective_orchestrator_context_tokens: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct AntigravityBridgeConfig {
    pub source_path: Option<String>,
    pub output_dir: Option<String>,
    pub electron_archive_path: Option<String>,
    #[serde(default = "default_true")]
    pub share_gemini_config: bool,
    pub sync_conversation_history: bool,
    pub sync_mcp_config: bool,
    pub default_cpa_api_key: Option<String>,
    pub connections: Vec<StoredModelConnection>,
}
impl Default for AntigravityBridgeConfig {
    fn default() -> Self {
        Self {
            source_path: None, output_dir: None, electron_archive_path: None,
            share_gemini_config: true, sync_conversation_history: false, sync_mcp_config: false,
            default_cpa_api_key: None, connections: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BridgeRuntimeBody {
    share_gemini_config: bool,
    sync_conversation_history: bool,
    sync_mcp_config: bool,
    diagnostics_dir: String,
    connections: Vec<ResolvedConnection>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BridgeRuntimeFile<'a> { updated_at: String, #[serde(flatten)] body: &'a BridgeRuntimeBody }

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CpaApiKeyOption { pub key: String, pub masked: String, pub remark: String }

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
    pub running_under_rosetta: bool,
    pub supported_versions: &'static [&'static str],
    pub bridge_root_dir: String,
    pub bridge_config_path: String,
    pub diagnostics_dir: String,
    pub profile_dir: String,
    pub share_gemini_config: bool,
    pub sync_conversation_history: bool,
    pub sync_mcp_config: bool,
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
    #[serde(flatten)]
    pub summary: history_sync::HistoryMergeSummary,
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
    pub sync_mcp_config: Option<bool>,
    pub default_cpa_api_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscoverModelsInput {
    pub source: String,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub cpa_api_key: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct AddModelEntryInput {
    pub id: String,
    pub display_name: Option<String>,
    pub reasoning_efforts: Vec<String>,
    pub reasoning_efforts_override: Option<Vec<String>>,
    pub context_tokens: Option<u32>,
    pub orchestrator_context_tokens: Option<u32>,
    pub orchestrator_only: Option<bool>,
    pub wire_mode: Option<String>,
    pub supports_images: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AddModelsInput {
    pub source: String,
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
    pub orchestrator_context_tokens: Option<u32>,
    pub clear_orchestrator_context: Option<bool>,
    pub orchestrator_only: Option<bool>,
    pub reasoning_efforts: Option<Vec<String>>,
    pub reasoning_efforts_override: Option<Vec<String>>,
    pub reset_reasoning_efforts: Option<bool>,
    pub wire_mode: Option<String>,
    pub supports_images: Option<bool>,
    pub enabled: Option<bool>,
}

fn bridge_root_dir() -> Result<PathBuf, String> { Ok(core_base_dir()?.join("antigravity-bridge")) }
fn trim_non_empty(raw: String) -> Option<String> { let t = raw.trim(); (!t.is_empty()).then(|| t.to_string()) }
fn trim_opt_path(raw: Option<&str>) -> Option<PathBuf> { raw.map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from) }
fn require_custom_base_url(raw: Option<&str>) -> Result<String, String> {
    let url = raw.map(str::trim).filter(|s| !s.is_empty())
        .ok_or_else(|| "Base URL is required for custom endpoints".to_string())?;
    wire::normalize_base_url(url)
}

fn read_bridge_config_at(root: &Path) -> Result<AntigravityBridgeConfig, String> {
    let path = root.join("config.json");
    if !path.is_file() { return Ok(AntigravityBridgeConfig::default()); }
    let raw = fs::read_to_string(&path).ctx("Failed to read Antigravity CPA config")?;
    if raw.trim().is_empty() { return Ok(AntigravityBridgeConfig::default()); }
    serde_json::from_str(&raw).ctx("Corrupt Antigravity CPA config")
}

fn write_bridge_config_at(root: &Path, config: &AntigravityBridgeConfig) -> Result<(), String> {
    write_bytes_atomically(&root.join("config.json"), &serde_json::to_vec_pretty(config).ctx("Failed to serialize Antigravity CPA config")?)
}

fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 6 { return "*".repeat(chars.len().max(4)); }
    format!("{}***{}", chars[..3].iter().collect::<String>(), chars[chars.len() - 3..].iter().collect::<String>())
}

fn cpa_summary_from_gui(gui: &GuiConfigFile, selected_override: Option<&str>) -> CpaEndpointSummary {
    let port = if gui.port == 0 { 8317 } else { gui.port };
    let selected_api_key = resolve_agent_api_key(gui, selected_override).to_string();
    let mut available_keys: Vec<CpaApiKeyOption> = gui.api_keys.iter().filter_map(|e| {
        let key = e.key.trim();
        (!key.is_empty()).then(|| CpaApiKeyOption { key: key.into(), masked: mask_secret(key), remark: e.remark.trim().into() })
    }).collect();
    if available_keys.is_empty() {
        available_keys.push(CpaApiKeyOption { masked: mask_secret(&selected_api_key), key: selected_api_key.clone(), remark: "Default".into() });
    }
    CpaEndpointSummary { base_url: format!("http://127.0.0.1:{port}/v1"), port, selected_api_key, available_keys }
}

fn normalize_wire_mode(raw: &str) -> String {
    match raw.trim() { "chat_completions" => "chat_completions", "responses" => "responses", _ => "auto" }.into()
}

fn resolve_connections(config: &AntigravityBridgeConfig, cpa: &CpaEndpointSummary) -> Vec<ResolvedConnection> {
    config.connections.iter().map(|row| {
        let is_cpa = row.source == "cpa";
        let mut core = row.core.clone();
        if is_cpa { core.base_url = cpa.base_url.clone(); }
        core.wire_mode = normalize_wire_mode(&core.wire_mode);
        let api_key = if is_cpa { cpa.selected_api_key.clone() } else { row.api_key.clone().unwrap_or_default() };
        ResolvedConnection { core, api_key }
    }).collect()
}

/// Writes `bridge-config.json` only when missing or content actually changed.
fn sync_bridge_config_at(root: &Path, config: &AntigravityBridgeConfig, cpa: &CpaEndpointSummary) -> Result<Vec<ResolvedConnection>, String> {
    let diag_dir = root.join("diagnostics");
    let body = BridgeRuntimeBody {
        share_gemini_config: config.share_gemini_config,
        sync_conversation_history: config.sync_conversation_history,
        sync_mcp_config: config.sync_mcp_config,
        diagnostics_dir: diag_dir.to_string_lossy().into_owned(),
        connections: resolve_connections(config, cpa),
    };
    let bridge_path = root.join("bridge-config.json");
    if bridge_path.is_file() {
        let cached = LAST_SYNCED_BRIDGE_CONFIG.lock().ok().is_some_and(|c| c.get(&bridge_path) == Some(&body));
        let disk_eq = cached
            || fs::read_to_string(&bridge_path).ok().and_then(|r| serde_json::from_str::<BridgeRuntimeBody>(&r).ok()).as_ref() == Some(&body);
        if disk_eq {
            if !cached {
                if let Ok(mut c) = LAST_SYNCED_BRIDGE_CONFIG.lock() { c.insert(bridge_path, body.clone()); }
            }
            return Ok(body.connections);
        }
    }
    fs::create_dir_all(&diag_dir).ctx("Failed to create diagnostics directory")?;
    let bytes = serde_json::to_vec_pretty(&BridgeRuntimeFile { updated_at: chrono::Utc::now().to_rfc3339(), body: &body })
        .ctx("Failed to serialize bridge-config.json")?;
    write_bytes_atomically(&bridge_path, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&bridge_path, fs::Permissions::from_mode(0o600));
    }
    if let Ok(mut c) = LAST_SYNCED_BRIDGE_CONFIG.lock() { c.insert(bridge_path, body.clone()); }
    Ok(body.connections)
}

fn history_dirs_for(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    let home = ecpa_core::runtime::resolve_home_dir()
        .map_err(|_| "Unable to determine user home directory for history sync".to_string())?;
    Ok((root.join("profile/gemini/ecpa-antigravity"), home.join(".gemini/antigravity")))
}

fn apply_history_mode_if_idle(root: &Path, config: &AntigravityBridgeConfig) -> Result<bool, String> {
    if builder::is_isolated_copy_running(&builder::executable_path_for(&builder::default_output_dir(root))) {
        return Ok(false);
    }
    let (copy_dir, orig_dir) = history_dirs_for(root)?;
    history_sync::apply_history_mode(&copy_dir, &orig_dir, config.sync_conversation_history)?;
    Ok(true)
}

fn source_path(config: &AntigravityBridgeConfig) -> PathBuf {
    trim_opt_path(config.source_path.as_deref()).unwrap_or_else(builder::default_source_path)
}

fn clear_missing_archive(config: &mut AntigravityBridgeConfig, previous: &Path) -> bool {
    if trim_opt_path(config.electron_archive_path.as_deref()).as_deref() != Some(previous)
        || !matches!(previous.try_exists(), Ok(false))
    {
        return false;
    }
    config.electron_archive_path = None;
    true
}

fn build_status_snapshot(root: &Path, config: &AntigravityBridgeConfig, gui: &GuiConfigFile) -> Result<AntigravityBridgeStatus, String> {
    let cpa = cpa_summary_from_gui(gui, config.default_cpa_api_key.as_deref());
    let resolved = sync_bridge_config_at(root, config, &cpa)?;
    let diag_dir = root.join("diagnostics");
    let (source, target) = builder::inspect_source(&source_path(config));
    let archive_name = target.archive_name();
    let electron = builder::inspect_electron_cache(&root.join("cache"), archive_name, trim_opt_path(config.electron_archive_path.as_deref()).as_deref());
    let (copy, original_running) = builder::inspect_built_copy_and_original(
        &builder::default_output_dir(root),
        history_sync::is_original_antigravity_running_in,
    );
    let diagnostics = wire::read_diagnostics(&diag_dir, &resolved);
    let local_history = history_dirs_for(root).map(|(c, o)| history_sync::inspect_local_history(&c, &o)).unwrap_or_default();

    Ok(AntigravityBridgeStatus {
        platform_supported: builder::platform_supported(),
        running_under_rosetta: builder::running_under_rosetta(),
        supported_versions: target.layouts(),
        bridge_root_dir: root.to_string_lossy().into_owned(),
        bridge_config_path: root.join("bridge-config.json").to_string_lossy().into_owned(),
        diagnostics_dir: diag_dir.to_string_lossy().into_owned(),
        profile_dir: root.join("profile").to_string_lossy().into_owned(),
        share_gemini_config: config.share_gemini_config,
        sync_conversation_history: config.sync_conversation_history,
        sync_mcp_config: config.sync_mcp_config,
        original_running,
        local_history,
        source,
        electron,
        copy,
        cpa,
        connections: resolved.into_iter().map(|r| PublicModelConnection {
            has_api_key: !r.api_key.trim().is_empty(),
            default_reasoning_efforts: wire::known_reasoning_efforts(&r.model),
            effective_orchestrator_context_tokens: wire::orchestrator_context_tokens_for(
                r.context_tokens,
                r.orchestrator_context_tokens,
            ),
            core: r.core,
        }).collect(),
        diagnostics,
    })
}

fn mirror_prefix_for_gui(gui: &GuiConfigFile) -> Option<String> {
    trim_non_empty(gui.active_custom_download_mirror.clone())
        .or_else(|| gui.download_source.github_proxy_prefix().map(str::to_string))
}

fn with_bridge_config<T>(f: impl FnOnce(&Path, &mut AntigravityBridgeConfig) -> Result<T, String>) -> Result<T, String> {
    let _guard = BRIDGE_CONFIG_LOCK.lock().map_err(|_| "Antigravity CPA lock is poisoned".to_string())?;
    let root = bridge_root_dir()?;
    let mut config = read_bridge_config_at(&root)?;
    f(&root, &mut config)
}

fn with_bridge_status(
    gui_state: &ecpa_core::runtime::State<'_, GuiConfigState>,
    f: impl FnOnce(&Path, &mut AntigravityBridgeConfig, &GuiConfigFile) -> Result<bool, String>,
) -> Result<AntigravityBridgeStatus, String> {
    with_bridge_config(|root, config| {
        let gui = gui_state.snapshot()?;
        if f(root, config, &gui)? { write_bridge_config_at(root, config)?; }
        build_status_snapshot(root, config, &gui)
    })
}

// ---------- RPC Commands ----------

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_get_status(gui_state: ecpa_core::runtime::State<'_, GuiConfigState>) -> Result<AntigravityBridgeStatus, String> {
    with_bridge_status(&gui_state, |_, _, _| Ok(false))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_save_settings(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    settings: SaveBridgeSettingsInput,
) -> Result<AntigravityBridgeStatus, String> {
    with_bridge_status(&gui_state, |root, config, _| {
        for (slot, val) in [
            (&mut config.source_path, settings.source_path),
            (&mut config.output_dir, settings.output_dir),
            (&mut config.electron_archive_path, settings.electron_archive_path),
            (&mut config.default_cpa_api_key, settings.default_cpa_api_key),
        ] {
            if let Some(v) = val { *slot = trim_non_empty(v); }
        }
        if let Some(share) = settings.share_gemini_config { config.share_gemini_config = share; }
        if let Some(sync_mcp) = settings.sync_mcp_config { config.sync_mcp_config = sync_mcp; }
        if let Some(sync) = settings.sync_conversation_history {
            if config.sync_conversation_history != sync {
                config.sync_conversation_history = sync;
                apply_history_mode_if_idle(root, config)?;
            }
        }
        Ok(true)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn antigravity_bridge_discover_models(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    input: DiscoverModelsInput,
) -> Result<Vec<wire::DiscoveredModel>, String> {
    let (base_url, api_key) = if input.source == "cpa" {
        let cfg = read_bridge_config_at(&bridge_root_dir()?)?;
        let summary = cpa_summary_from_gui(&gui_state.snapshot()?, input.cpa_api_key.as_deref().or(cfg.default_cpa_api_key.as_deref()));
        (summary.base_url, Some(summary.selected_api_key))
    } else {
        (require_custom_base_url(input.base_url.as_deref())?, input.api_key.and_then(trim_non_empty))
    };
    wire::discover_models(&base_url, api_key.as_deref()).await
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_add_models(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    input: AddModelsInput,
) -> Result<AntigravityBridgeStatus, String> {
    if input.models.is_empty() { return Err("Please select at least one model to add.".to_string()); }
    let is_cpa = input.source != "custom";
    let normalized_base = if is_cpa { String::new() } else { require_custom_base_url(input.base_url.as_deref())? };
    let custom_key = (!is_cpa).then(|| input.api_key.and_then(trim_non_empty)).flatten();

    with_bridge_status(&gui_state, |_, config, _| {
        let dedup: HashMap<String, AddModelEntryInput> = input.models.into_iter()
            .filter_map(|e| trim_non_empty(e.id.clone()).map(|id| (id, e))).collect();
        let source_str = if is_cpa { "cpa" } else { "custom" };
        for (model_id, details) in dedup {
            let efforts = wire::normalize_reasoning_efforts(&details.reasoning_efforts);
            let effort_override = details.reasoning_efforts_override.as_ref().map(|e| wire::normalize_reasoning_efforts(e));
            let ctx = details.context_tokens.and_then(|v| wire::validate_context_tokens(v).ok());
            let orch_ctx = details.orchestrator_context_tokens.and_then(|v| wire::validate_context_tokens(v).ok());
            if let Some(row) = config.connections.iter_mut().find(|i| {
                i.source == source_str && i.model == model_id && (is_cpa || i.base_url == normalized_base)
            }) {
                if let Some(c) = ctx.filter(|_| row.context_tokens == wire::DEFAULT_CONTEXT_TOKENS) { row.context_tokens = c; }
                if let Some(oc) = orch_ctx { row.orchestrator_context_tokens = Some(oc); }
                if let Some(oo) = details.orchestrator_only { row.orchestrator_only = oo; }
                if let Some(ov) = effort_override {
                    row.reasoning_efforts = ov.clone();
                    row.reasoning_efforts_override = Some(ov);
                } else if !efforts.is_empty() {
                    row.reasoning_efforts = efforts;
                }
                if let Some(name) = details.display_name { row.display_name = trim_non_empty(name); }
                if let Some(mode) = details.wire_mode { row.wire_mode = normalize_wire_mode(&mode); }
                if let Some(img) = details.supports_images { row.supports_images = img; }
                if !is_cpa && custom_key.is_some() { row.api_key = custom_key.clone(); }
                row.enabled = true;
            } else {
                let initial_efforts = if let Some(ref ov) = effort_override {
                    ov.clone()
                } else if !efforts.is_empty() {
                    efforts
                } else {
                    wire::default_reasoning_efforts()
                };
                config.connections.push(StoredModelConnection {
                    core: ConnectionCore {
                        id: uuid::Uuid::new_v4().to_string(),
                        source: source_str.into(),
                        model: model_id,
                        display_name: details.display_name.and_then(trim_non_empty),
                        base_url: normalized_base.clone(),
                        wire_mode: details.wire_mode.as_deref().map_or_else(default_wire_mode, normalize_wire_mode),
                        context_tokens: ctx.unwrap_or(wire::DEFAULT_CONTEXT_TOKENS),
                        orchestrator_context_tokens: orch_ctx,
                        orchestrator_only: details.orchestrator_only.unwrap_or(false),
                        reasoning_efforts: initial_efforts,
                        reasoning_efforts_override: effort_override,
                        supports_images: details.supports_images.unwrap_or(true),
                        enabled: true,
                    },
                    api_key: custom_key.clone(),
                });
            }
        }
        Ok(true)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_update_model(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    input: UpdateModelInput,
) -> Result<AntigravityBridgeStatus, String> {
    with_bridge_status(&gui_state, |_, config, _| {
        let row = config.connections.iter_mut().find(|i| i.id == input.id)
            .ok_or_else(|| "Model connection not found.".to_string())?;
        if let Some(ctx) = input.context_tokens { row.context_tokens = wire::validate_context_tokens(ctx)?; }
        if input.clear_orchestrator_context == Some(true) {
            row.orchestrator_context_tokens = None;
        } else if let Some(oc) = input.orchestrator_context_tokens {
            row.orchestrator_context_tokens = Some(wire::validate_context_tokens(oc)?);
        }
        if let Some(oo) = input.orchestrator_only { row.orchestrator_only = oo; }
        if input.reset_reasoning_efforts == Some(true) {
            row.reasoning_efforts_override = None;
            row.reasoning_efforts = wire::known_reasoning_efforts(&row.model);
        } else if let Some(ov) = input.reasoning_efforts_override {
            let norm = wire::normalize_reasoning_efforts(&ov);
            row.reasoning_efforts = norm.clone();
            row.reasoning_efforts_override = Some(norm);
        } else if let Some(e) = input.reasoning_efforts {
            let norm = wire::normalize_reasoning_efforts(&e);
            row.reasoning_efforts = norm.clone();
            row.reasoning_efforts_override = Some(norm);
        }
        if let Some(m) = input.wire_mode { row.wire_mode = normalize_wire_mode(&m); }
        if let Some(img) = input.supports_images { row.supports_images = img; }
        if let Some(en) = input.enabled { row.enabled = en; }
        if let Some(name) = input.display_name { row.display_name = trim_non_empty(name); }
        Ok(true)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_remove_model(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    id: String,
) -> Result<AntigravityBridgeStatus, String> {
    with_bridge_status(&gui_state, |_, config, _| { config.connections.retain(|i| i.id != id); Ok(true) })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn antigravity_bridge_test_model(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
    id: String,
    mode: String,
) -> Result<wire::ModelTestResult, String> {
    let r = with_bridge_config(|_, config| {
        let cpa = cpa_summary_from_gui(&gui_state.snapshot()?, config.default_cpa_api_key.as_deref());
        resolve_connections(config, &cpa).into_iter().find(|c| c.id == id)
            .ok_or_else(|| "Model connection not found.".to_string())
    })?;
    if mode == "tools" {
        wire::test_connection_tools(&r.base_url, &r.api_key, &r.model, &r.wire_mode).await
    } else {
        wire::test_connection_chat(&r.base_url, &r.api_key, &r.model, &r.wire_mode).await
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn antigravity_bridge_download_electron(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<AntigravityBridgeStatus, String> {
    let _build_guard = BRIDGE_BUILD_LOCK.lock().await;
    let (cache_dir, archive_name) = with_bridge_config(|root, config| {
        Ok((root.join("cache"), builder::BuildTarget::for_source(&source_path(config))?.archive_name()))
    })?;
    builder::download_electron_runtime(&cache_dir, archive_name, mirror_prefix_for_gui(&gui_state.snapshot()?).as_deref()).await?;
    with_bridge_status(&gui_state, |_, _, _| Ok(false))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn antigravity_bridge_build_copy(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<AntigravityBridgeStatus, String> {
    if !builder::platform_supported() {
        return Err("Antigravity CPA copy building is currently supported on Windows x64 and macOS (Apple Silicon / Intel).".to_string());
    }
    let _build_guard = BRIDGE_BUILD_LOCK.lock().await;
    let (source_path, output_dir, cache_dir, electron_override, mirror, root) = with_bridge_config(|root, config| {
        let gui = gui_state.snapshot()?;
        sync_bridge_config_at(root, config, &cpa_summary_from_gui(&gui, config.default_cpa_api_key.as_deref()))?;
        let output_dir = builder::default_output_dir(root);
        if builder::is_isolated_copy_running(&builder::executable_path_for(&output_dir)) {
            return Err("Please close Antigravity CPA before rebuilding its copy.".to_string());
        }
        Ok((
            source_path(config),
            output_dir,
            root.join("cache"),
            trim_opt_path(config.electron_archive_path.as_deref()),
            mirror_prefix_for_gui(&gui),
            root.to_path_buf(),
        ))
    })?;

    let archive_name = builder::BuildTarget::for_source(&source_path)?.archive_name();
    let mut electron = builder::inspect_electron_cache(&cache_dir, archive_name, electron_override.as_deref());
    let missing_override = electron_override.filter(|_| !electron.local_override);
    if !electron.verified {
        if electron.local_override {
            return Err(electron.error.unwrap_or_else(|| "Selected local Electron archive failed verification.".into()));
        }
        electron = builder::download_electron_runtime(&cache_dir, archive_name, mirror.as_deref()).await?;
        if !electron.verified {
            return Err(electron.error.unwrap_or_else(|| "Electron runtime verification failed after download.".into()));
        }
    }
    let (archive, checksums) = (PathBuf::from(electron.archive_path), PathBuf::from(electron.checksums_path));
    tokio::task::spawn_blocking(move || {
        builder::build_isolated_copy_for_host(&builder::BuildIsolatedCopyArgs {
            source_dir: &source_path, electron_archive: &archive, electron_checksums: &checksums, output_dir: &output_dir,
            bridge_config_path: &root.join("bridge-config.json"), diagnostics_dir: &root.join("diagnostics"),
            profile_dir: &root.join("profile"), skip_strict_source_hashes: false, skip_binary_patch: false, skip_codesign: false,
        })
        .map(|_| ())
    })
    .await
    .ctx("Antigravity CPA build worker panicked")??;
    with_bridge_status(&gui_state, |_, config, _| {
        Ok(missing_override.as_deref().is_some_and(|path| clear_missing_archive(config, path)))
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_remove_copy(gui_state: ecpa_core::runtime::State<'_, GuiConfigState>) -> Result<AntigravityBridgeStatus, String> {
    with_bridge_status(&gui_state, |root, _, _| { builder::remove_isolated_copy(&builder::default_output_dir(root))?; Ok(false) })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_launch_copy(gui_state: ecpa_core::runtime::State<'_, GuiConfigState>) -> Result<AntigravityBridgeStatus, String> {
    with_bridge_status(&gui_state, |root, config, gui| {
        sync_bridge_config_at(root, config, &cpa_summary_from_gui(gui, config.default_cpa_api_key.as_deref()))?;
        apply_history_mode_if_idle(root, config)?;
        builder::launch_isolated_copy(&builder::default_output_dir(root))?;
        Ok(false)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_open_directory(target: String) -> Result<(), String> {
    let root = bridge_root_dir()?;
    let path = match target.as_str() {
        "copy" => builder::default_output_dir(&root),
        "diagnostics" => root.join("diagnostics"),
        "cache" => root.join("cache"),
        "profile" => root.join("profile"),
        _ => root,
    };
    #[cfg(target_os = "macos")]
    if target == "copy" {
        if path.exists() {
            return builder::spawn_detached("open", &["-R".as_ref(), path.as_os_str()]).path_ctx("reveal in Finder", &path);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).path_ctx("prepare directory", parent)?;
            return open_directory_in_file_manager(parent);
        }
    }
    fs::create_dir_all(&path).path_ctx("prepare directory", &path)?;
    open_directory_in_file_manager(&path)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_merge_history_to_original(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<MergeHistoryResponse, String> {
    with_bridge_config(|root, config| {
        let copy_exe = builder::executable_path_for(&builder::default_output_dir(root));
        let (copy_running, orig_running) = builder::with_process_snapshot(copy_exe.is_file() || cfg!(target_os = "macos"), |sys| {
            (builder::is_isolated_copy_running_in(sys, &copy_exe), history_sync::is_original_antigravity_running_in(sys))
        });
        if copy_running {
            return Err("请先关闭 Antigravity CPA 再合并会话数据。".to_string());
        }
        if orig_running {
            return Err("请先关闭原版 Antigravity 再合并会话数据。".to_string());
        }
        let (copy_dir, orig_dir) = history_dirs_for(root)?;
        let summary = history_sync::merge_local_history_to_original(&copy_dir, &orig_dir)?;
        let status = build_status_snapshot(root, config, &gui_state.snapshot()?)?;
        Ok(MergeHistoryResponse { summary, status })
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn antigravity_bridge_get_diagnostics(
    gui_state: ecpa_core::runtime::State<'_, GuiConfigState>,
) -> Result<wire::DiagnosticsSnapshot, String> {
    with_bridge_config(|root, config| {
        let cpa = cpa_summary_from_gui(&gui_state.snapshot()?, config.default_cpa_api_key.as_deref());
        Ok(wire::read_diagnostics(&root.join("diagnostics"), &resolve_connections(config, &cpa)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clearing_a_missing_archive_preserves_new_or_restored_selections() {
        let path = ecpa_core::unique_test_temp_path("agy-old-archive");
        let mut config = AntigravityBridgeConfig {
            electron_archive_path: Some("new.zip".into()),
            ..Default::default()
        };
        assert!(!clear_missing_archive(&mut config, &path));
        assert_eq!(config.electron_archive_path.as_deref(), Some("new.zip"));
        config.electron_archive_path = Some(path.to_string_lossy().into_owned());
        fs::write(&path, b"restored").unwrap();
        assert!(!clear_missing_archive(&mut config, &path));
        fs::remove_file(&path).unwrap();
        assert!(clear_missing_archive(&mut config, &path));
        assert!(config.electron_archive_path.is_none());
    }

    #[test]
    fn config_roundtrip_and_bridge_sync_in_temp_dir() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-bridge-config");
        let mut cfg = AntigravityBridgeConfig::default();
        cfg.connections.push(StoredModelConnection {
            core: ConnectionCore {
                id: "test-conn-1".to_string(),
                source: "cpa".to_string(),
                model: "claude-opus-4-6".to_string(),
                display_name: Some("Claude Opus 4.6".to_string()),
                base_url: String::new(),
                wire_mode: "chat_completions".to_string(),
                context_tokens: 512_000,
                orchestrator_context_tokens: Some(300_000),
                orchestrator_only: false,
                reasoning_efforts: vec!["low".to_string(), "high".to_string()],
                reasoning_efforts_override: None,
                supports_images: true,
                enabled: true,
            },
            api_key: None,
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

        let bridge_raw = fs::read_to_string(root.join("bridge-config.json")).unwrap();
        let bridge_json: serde_json::Value = serde_json::from_str(&bridge_raw).unwrap();
        assert_eq!(bridge_json["connections"][0]["baseUrl"].as_str(), Some("http://127.0.0.1:8317/v1"));
        assert_eq!(bridge_json["connections"][0]["apiKey"].as_str(), Some("sk-cpa-secret"));

        // Dirty-check: second sync with identical config must not rewrite bridge-config.json
        let first_updated_at = bridge_json["updatedAt"].as_str().unwrap().to_string();
        sync_bridge_config_at(&root, &reloaded, &cpa).unwrap();
        let second_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join("bridge-config.json")).unwrap()).unwrap();
        assert_eq!(second_json["updatedAt"].as_str(), Some(first_updated_at.as_str()));

        // Mutating a setting must trigger a rewrite
        let mut modified = reloaded;
        modified.share_gemini_config = false;
        sync_bridge_config_at(&root, &modified, &cpa).unwrap();
        let third_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join("bridge-config.json")).unwrap()).unwrap();
        assert_eq!(third_json["shareGeminiConfig"].as_bool(), Some(false));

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
        assert_eq!(minimal.reasoning_efforts, vec!["low", "medium", "high", "xhigh", "max"]);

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

    #[test]
    fn sha256_cache_invalidates_on_content_change_and_public_json_contract_preserved() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-cache-contract");
        fs::create_dir_all(&root).unwrap();
        let f = root.join("sample.bin");
        fs::write(&f, b"hello-v1").unwrap();
        let h1 = builder::sha256_file(&f).unwrap();
        assert_eq!(h1, ecpa_core::sha256_file(&f).unwrap());

        // Atomic replace (new inode + new len) invalidates cache
        ecpa_core::write_bytes_atomically(&f, b"hello-v2-updated").unwrap();
        let h2 = builder::sha256_file(&f).unwrap();
        assert_ne!(h1, h2);
        assert_eq!(h2, ecpa_core::sha256_file(&f).unwrap());

        // Verify PublicModelConnection and MergeHistoryResponse flattened JSON keys
        let pub_conn = PublicModelConnection {
            core: ConnectionCore {
                id: "id1".into(), source: "cpa".into(), model: "gpt-5.4".into(),
                display_name: None, base_url: "http://127.0.0.1:8317/v1".into(),
                wire_mode: "auto".into(), context_tokens: 512_000,
                orchestrator_context_tokens: None, orchestrator_only: false,
                reasoning_efforts: vec!["low".into()], reasoning_efforts_override: None,
                supports_images: true, enabled: true,
            },
            has_api_key: true,
            default_reasoning_efforts: vec!["low".into()],
            effective_orchestrator_context_tokens: 353_000,
        };
        let v = serde_json::to_value(&pub_conn).unwrap();
        for key in [
            "id", "source", "model", "displayName", "baseUrl", "hasApiKey", "wireMode",
            "contextTokens", "effectiveOrchestratorContextTokens", "orchestratorOnly",
            "reasoningEfforts", "defaultReasoningEfforts", "supportsImages", "enabled",
        ] {
            assert!(v.get(key).is_some(), "missing key {key} in PublicModelConnection");
        }
        assert!(v["displayName"].is_null());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bench_status_snapshot_and_hot_paths() {
        use std::io::Write;
        use std::time::Instant;

        let root = ecpa_core::unique_test_temp_path("cpa-agy-perf-bench");
        let src_dir = root.join("source");
        let res_dir = src_dir.join("resources");
        let bin_dir = res_dir.join("bin");
        let unpacked_dir = res_dir.join("app.asar.unpacked");
        let cache_dir = root.join("cache");
        let diag_dir = root.join("diagnostics");
        for d in [&bin_dir, &unpacked_dir, &cache_dir, &diag_dir] {
            fs::create_dir_all(d).unwrap();
        }

        // Build realistic large dummy artifacts (~60 MB hashed + ~16 MB external-calls.jsonl)
        let app_src = root.join("app-src");
        fs::create_dir_all(&app_src).unwrap();
        fs::write(app_src.join("package.json"), r#"{"name":"antigravity","version":"2.36.0"}"#).unwrap();
        fs::write(app_src.join("bundle.bin"), vec![0x5Au8; 16 * 1024 * 1024]).unwrap();
        let asar_path = res_dir.join("app.asar");
        asar::pack_asar(&app_src, &asar_path, None).unwrap();

        let ls_path = bin_dir.join("language_server.exe");
        fs::write(&ls_path, vec![0xA5u8; 16 * 1024 * 1024]).unwrap();
        fs::write(unpacked_dir.join("addon.node"), vec![0x3Cu8; 4 * 1024 * 1024]).unwrap();

        let archive_name = builder::BuildTarget::for_source(&src_dir).unwrap().archive_name();
        let electron_zip = cache_dir.join(archive_name);
        fs::write(&electron_zip, vec![0x7Eu8; 24 * 1024 * 1024]).unwrap();
        let electron_hash = ecpa_core::sha256_file(&electron_zip).unwrap();
        fs::write(
            cache_dir.join(builder::ELECTRON_CHECKSUMS_FILE),
            format!("{electron_hash} *{archive_name}\n"),
        )
        .unwrap();

        let calls_path = diag_dir.join("external-calls.jsonl");
        {
            let mut w = std::io::BufWriter::with_capacity(256 * 1024, fs::File::create(&calls_path).unwrap());
            let pad = "p".repeat(160);
            for i in 0..70_000u64 {
                if i % 20 == 0 {
                    writeln!(w, r#"{{"variant":"system","hash":"h{i}","pad":"{pad}"}}"#).unwrap();
                }
                writeln!(w, r#"{{"at":"2026-01-01T00:00:00Z","model":"gpt-5.4","session":"s-{i}","promptTokens":{i},"pad":"{pad}"}}"#).unwrap();
            }
            w.flush().unwrap();
        }

        let cfg = AntigravityBridgeConfig {
            source_path: Some(src_dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let gui = GuiConfigFile::default();

        // BEFORE baseline (uncached 60MB SHA-256 + full JSONL read + 2x full sysinfo)
        builder::clear_metadata_caches();
        let t_before = Instant::now();
        let _ = ecpa_core::sha256_file(&asar_path).unwrap();
        let _ = ecpa_core::sha256_file(&ls_path).unwrap();
        let _ = ecpa_core::sha256_file(&unpacked_dir.join("addon.node")).unwrap();
        let _ = ecpa_core::sha256_file(&electron_zip).unwrap();
        let hash_before_ms = t_before.elapsed().as_secs_f64() * 1000.0;
        let naive_tail: Vec<Option<String>> = {
            let raw = fs::read_to_string(&calls_path).unwrap();
            let mut out = Vec::new();
            for line in raw.lines().rev() {
                if out.len() >= 50 { break; }
                let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue; };
                if v.get("variant").is_some() { continue; }
                out.push(v.get("session").and_then(serde_json::Value::as_str).map(str::to_string));
            }
            out
        };
        for _ in 0..2 {
            let mut sys = sysinfo::System::new();
            sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
            let _ = sys.processes().len();
        }
        let before_ms = t_before.elapsed().as_secs_f64() * 1000.0;

        // Warm-up 1 call (populates SHA-256, ASAR version, and bridge-config dirty cache)
        let snap = build_status_snapshot(&root, &cfg, &gui).unwrap();
        let _ = builder::sha256_file(&asar_path).unwrap();
        let _ = builder::sha256_file(&ls_path).unwrap();
        let _ = builder::tree_sha256(&unpacked_dir).unwrap();
        assert!(snap.electron.verified);
        let fast_tail: Vec<Option<String>> = snap.diagnostics.recent_calls.iter().map(|r| r.session.clone()).collect();
        assert_eq!(fast_tail, naive_tail);

        // AFTER (warm cached status snapshot + cached source hashes, averaged over 20 runs)
        const ITERS: u32 = 20;
        let t_after = Instant::now();
        for _ in 0..ITERS {
            let s = build_status_snapshot(&root, &cfg, &gui).unwrap();
            let _ = builder::sha256_file(&asar_path).unwrap();
            let _ = builder::sha256_file(&ls_path).unwrap();
            let _ = builder::tree_sha256(&unpacked_dir).unwrap();
            assert!(s.electron.verified);
            assert_eq!(s.diagnostics.recent_calls.len(), 50);
        }
        let after_ms = (t_after.elapsed().as_secs_f64() * 1000.0) / f64::from(ITERS);

        // Isolated cached-hash & tail-reader sub-benchmarks
        let t_hash_warm = Instant::now();
        for _ in 0..ITERS {
            let _ = builder::sha256_file(&asar_path).unwrap();
            let _ = builder::sha256_file(&ls_path).unwrap();
            let _ = builder::tree_sha256(&unpacked_dir).unwrap();
            let _ = builder::sha256_file(&electron_zip).unwrap();
        }
        let hash_after_ms = (t_hash_warm.elapsed().as_secs_f64() * 1000.0) / f64::from(ITERS);

        let t_tail_naive = Instant::now();
        let _ = fs::read_to_string(&calls_path).unwrap().lines().rev().take(60).count();
        let tail_naive_ms = t_tail_naive.elapsed().as_secs_f64() * 1000.0;
        let t_tail_fast = Instant::now();
        let tail_recs = wire::read_recent_external_calls(&calls_path, 50);
        let tail_fast_ms = t_tail_fast.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(tail_recs.len(), 50);

        let speedup = before_ms / after_ms.max(0.001);
        let hash_speedup = hash_before_ms / hash_after_ms.max(0.0001);
        println!(
            "[bench] status_snapshot (60MB artifacts + 16MB JSONL): before={before_ms:.2}ms -> after={after_ms:.2}ms ({speedup:.1}x) | sha256_60MB: {hash_before_ms:.2}ms -> {hash_after_ms:.3}ms ({hash_speedup:.0}x) | tail_16MB: {tail_naive_ms:.2}ms -> {tail_fast_ms:.2}ms"
        );
        assert!(speedup > 5.0, "expected >5x speedup, got {speedup:.1}x ({before_ms:.2}ms -> {after_ms:.2}ms)");

        let _ = fs::remove_dir_all(&root);
    }
}
