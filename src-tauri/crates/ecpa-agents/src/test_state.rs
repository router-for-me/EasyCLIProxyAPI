use ecpa_core::ClaudeDesktopModelMappings;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{LazyLock, Mutex},
};

pub(crate) const AGENT_PHASE_APPLYING: &str = "applying";
pub(crate) const AGENT_PHASE_ACTIVE: &str = "active";
pub(crate) const AGENT_PHASE_RESTORING: &str = "restoring";
pub(crate) const AGENT_PHASE_RECOVERY: &str = "recovery";
pub(crate) const AGENT_MODIFICATION_STATE_CONFLICT: &str = "conflict";

pub(crate) static CODEX_APPLIED_STATES: LazyLock<Mutex<HashMap<PathBuf, AgentAppliedState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentModificationRecord {
    pub(crate) version: u8,
    pub(crate) client: String,
    pub(crate) phase: String,
    pub(crate) model: String,
    pub(crate) files: Vec<AgentModificationFile>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentModificationFile {
    pub(crate) path: PathBuf,
    pub(crate) backup_path: PathBuf,
    pub(crate) existed_before: bool,
    pub(crate) original_sha256: Option<String>,
    pub(crate) managed_sha256: String,
}

pub(crate) struct AgentModificationInspection {
    pub(crate) enabled: bool,
    pub(crate) state: String,
    pub(crate) backup_available: bool,
    pub(crate) warnings: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentAppliedState {
    pub(crate) version: u8,
    pub(crate) client: String,
    pub(crate) model: String,
    #[serde(default)]
    pub(crate) configuration_revision: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) backup_files: Vec<AgentAppliedBackupFile>,
    pub(crate) updated_at_unix: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentAppliedBackupFile {
    pub(crate) path: PathBuf,
    pub(crate) backup_path: PathBuf,
    pub(crate) existed_before: bool,
}
