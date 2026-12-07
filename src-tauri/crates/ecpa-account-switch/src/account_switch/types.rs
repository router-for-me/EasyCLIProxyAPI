use ecpa_core::AgentClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SwitchPlatformId {
    Codex,
    ClaudeCode,
    Antigravity,
    Grok,
    Kimi,
    GithubCopilot,
    WindsurfDevin,
    Workbuddy,
    WorkbuddyAi,
    Zcode,
    ClaudeDesktop,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PlatformSpec {
    pub(crate) id: SwitchPlatformId,
    pub(crate) slug: &'static str,
    pub(crate) display_name: &'static str,
    pub(crate) category: PlatformCategory,
    pub(crate) supports_oauth: bool,
    pub(crate) supports_cpa_import: bool,
    pub(crate) supports_client_restart: bool,
    pub(crate) sync_targets: &'static [&'static str],
    pub(crate) agent_clients: &'static [AgentClient],
    pub(crate) aliases: &'static [&'static str],
    pub(crate) cpa_aliases: &'static [&'static str],
    pub(crate) cpa_file_prefixes: &'static [&'static str],
}

const fn pspec(
    id: SwitchPlatformId,
    slug: &'static str,
    display_name: &'static str,
    category: PlatformCategory,
    flags: (bool, bool, bool),
    sync_targets: &'static [&'static str],
    agent_clients: &'static [AgentClient],
    aliases: &'static [&'static str],
    cpa_aliases: &'static [&'static str],
    cpa_file_prefixes: &'static [&'static str],
) -> PlatformSpec {
    PlatformSpec {
        id, slug, display_name, category,
        supports_oauth: flags.0, supports_cpa_import: flags.1, supports_client_restart: flags.2,
        sync_targets, agent_clients, aliases, cpa_aliases, cpa_file_prefixes,
    }
}

#[cfg(target_os = "windows")]
const CODEX_SYNC: &[&str] = &["opencode", "openclaw", "hermes", "wsl"];
#[cfg(not(target_os = "windows"))]
const CODEX_SYNC: &[&str] = &["opencode", "openclaw", "hermes"];

use PlatformCategory::{AiIde, OfficialCli};
use SwitchPlatformId::*;

pub(crate) const PLATFORM_SPECS: [PlatformSpec; 11] = [
    pspec(Codex, "codex", "Codex", OfficialCli, (true, true, true), CODEX_SYNC, &[AgentClient::Codex], &["codex", "openai"], &["codex", "openai", "chatgpt"], &["codex-"]),
    pspec(ClaudeCode, "claude_code", "Claude Code", OfficialCli, (true, true, false), &[], &[AgentClient::ClaudeCode], &["claude_code", "claudecode", "claude"], &["claude", "anthropic", "claude-code"], &["claude-", "anthropic-"]),
    pspec(Antigravity, "antigravity", "Antigravity", OfficialCli, (false, true, true), &[], &[AgentClient::AntigravityCli], &["antigravity", "antigravity_cli", "agy"], &["antigravity", "gemini-cli", "cloudcode"], &["antigravity-"]),
    pspec(Grok, "grok", "Grok / xAI", OfficialCli, (true, true, false), &["opencode"], &[AgentClient::GrokBuild], &["grok", "xai", "grok_build"], &["xai", "grok", "grok-build"], &["xai-", "grok-"]),
    pspec(Kimi, "kimi", "Kimi Code", OfficialCli, (true, true, false), &[], &[AgentClient::KimiCode], &["kimi", "kimi_code", "kimi_ai"], &["kimi", "kimi-ai", "kimi-code"], &["kimi-"]),
    pspec(GithubCopilot, "github_copilot", "GitHub Copilot", AiIde, (true, false, true), &["opencode"], &[AgentClient::VscodeCopilot, AgentClient::CopilotCli], &["github_copilot", "copilot", "vscode_copilot", "copilot_cli"], &["copilot", "github-copilot"], &[]),
    pspec(WindsurfDevin, "windsurf_devin", "Devin / Windsurf", AiIde, (false, true, true), &[], &[], &["windsurf_devin", "windsurf", "devin"], &["devin", "windsurf"], &["devin-", "windsurf-"]),
    pspec(Workbuddy, "workbuddy", "WorkBuddy", AiIde, (false, false, true), &[], &[AgentClient::WorkBuddy], &["workbuddy"], &["workbuddy"], &[]),
    pspec(WorkbuddyAi, "workbuddy_ai", "WorkBuddy AI", AiIde, (false, false, true), &[], &[AgentClient::WorkBuddy], &["workbuddy_ai", "workbuddyai"], &["workbuddy-ai"], &[]),
    pspec(Zcode, "zcode", "ZCode", AiIde, (false, false, true), &[], &[AgentClient::ZCode], &["zcode", "zai"], &["zcode", "zai"], &[]),
    pspec(ClaudeDesktop, "claude_desktop", "Claude Desktop", AiIde, (false, false, true), &[], &[AgentClient::ClaudeDesktop], &["claude_desktop", "claudedesktop"], &[], &[]),
];

impl SwitchPlatformId {
    pub(crate) const ALL: [Self; 11] = [
        Codex, ClaudeCode, Antigravity, Grok, Kimi, GithubCopilot,
        WindsurfDevin, Workbuddy, WorkbuddyAi, Zcode, ClaudeDesktop,
    ];
    pub(crate) const fn spec(self) -> &'static PlatformSpec { &PLATFORM_SPECS[self as usize] }
    pub(crate) const fn as_str(self) -> &'static str { self.spec().slug }
    pub(crate) const fn display_name(self) -> &'static str { self.spec().display_name }
    pub(crate) const fn category(self) -> PlatformCategory { self.spec().category }
    pub(crate) const fn supports_oauth(self) -> bool { self.spec().supports_oauth }
    pub(crate) const fn supports_cpa_import(self) -> bool { self.spec().supports_cpa_import }
    pub(crate) const fn supports_client_restart(self) -> bool { self.spec().supports_client_restart }
    pub(crate) const fn supported_sync_targets(self) -> &'static [&'static str] { self.spec().sync_targets }
    pub(crate) const fn agent_clients(self) -> &'static [AgentClient] { self.spec().agent_clients }

    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let normalized = raw.trim().to_ascii_lowercase().replace('-', "_");
        PLATFORM_SPECS
            .iter()
            .find(|s| s.aliases.contains(&normalized.as_str()))
            .map(|s| s.id)
            .ok_or_else(|| format!("Unsupported switch platform: {normalized}"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PlatformCategory { OfficialCli, AiIde }

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProxyMode { #[default] Direct, CpaProxy, CustomProxy, Unknown }

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AccountSource { #[default] Local, Oauth, CpaImport, JsonImport }

macro_rules! camel_dtos {
    ($($(#[$meta:meta])* struct $name:ident { $($(#[$fmeta:meta])* $field:ident : $ty:ty),* $(,)? })*) => {
        $(
            $(#[$meta])*
            #[serde(rename_all = "camelCase")]
            pub(crate) struct $name { $( $(#[$fmeta])* pub(crate) $field: $ty, )* }
        )*
    };
}

camel_dtos! {
    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct ProxyInspection {
        mode: ProxyMode,
        detail: Option<String>,
        can_decouple: bool,
        config_paths: Vec<String>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct SyncTargetInfo { id: String, label: String, installed: bool, target_path: Option<String> }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct QuotaMetric {
        id: String, label: String,
        remaining_percent: Option<f64>, used_percent: Option<f64>,
        reset_at: Option<i64>, detail: Option<String>,
    }
    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct QuotaSnapshot {
        fetched_at: i64,
        plan: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan_expires_at: Option<i64>,
        metrics: Vec<QuotaMetric>,
        error: Option<String>,
    }
    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct PlatformCredentials {
        #[serde(default, skip_serializing_if = "Option::is_none")] access_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] refresh_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] id_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] api_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] session_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] token_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] scope: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] expires_at: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] plan_expires_at: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] account_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] organization_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] project_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] domain: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] api_server_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] provider_region: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] snapshot_id: Option<String>,
        #[serde(default, skip_serializing_if = "HashMap::is_empty")] extra: HashMap<String, Value>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct AccountRecord {
        id: String, platform: SwitchPlatformId, label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] email: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] account_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] plan_type: Option<String>,
        #[serde(default)] fingerprint: String,
        #[serde(default)] tags: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] group_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] notes: Option<String>,
        #[serde(default)] source: AccountSource,
        created_at: i64, updated_at: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")] last_used_at: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] last_quota: Option<QuotaSnapshot>,
        #[serde(default)] credentials: PlatformCredentials,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct AccountSummary {
        id: String, platform: SwitchPlatformId, label: String,
        email: Option<String>, account_id: Option<String>, plan_type: Option<String>,
        fingerprint: String, tags: Vec<String>, group_id: Option<String>, notes: Option<String>,
        source: AccountSource, created_at: i64, updated_at: i64,
        last_used_at: Option<i64>, token_expires_at: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] plan_expires_at: Option<i64>,
        has_refresh_token: bool, last_quota: Option<QuotaSnapshot>, is_active: bool,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct AccountGroup {
        id: String, name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] color: Option<String>,
        #[serde(default)] order: i32,
    }
    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct LocalCredentialPreview {
        detected: bool, label: Option<String>, email: Option<String>,
        account_id: Option<String>, fingerprint: Option<String>, matched_account_id: Option<String>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct PlatformRuntimeStatus {
        platform: SwitchPlatformId, category: PlatformCategory, display_name: String,
        installed: bool, running: bool, running_pids: Vec<u32>, proxy: ProxyInspection,
        active_account_id: Option<String>, local_credential: LocalCredentialPreview,
        account_count: usize, supports_oauth: bool, supports_cpa_import: bool,
        supports_client_restart: bool, sync_targets: Vec<SyncTargetInfo>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct AccountSwitchCatalog {
        vault_dir: String, platforms: Vec<PlatformRuntimeStatus>, groups: Vec<AccountGroup>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct PlatformAccountsPayload {
        platform: SwitchPlatformId, status: PlatformRuntimeStatus,
        accounts: Vec<AccountSummary>, groups: Vec<AccountGroup>,
    }
    #[derive(Clone, Debug, Deserialize)]
    struct SwitchAccountOptions {
        #[serde(default = "default_true")] refresh_before_switch: bool,
        #[serde(default = "default_true")] decouple_cpa_proxy: bool,
        #[serde(default)] sync_targets: Vec<String>,
        #[serde(default)] restart_client: bool,
        #[serde(default)] config_directories: Option<ecpa_core::agent_shared::AgentConfigDirectories>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct SyncTargetResult { target: String, status: String, message: Option<String> }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct SwitchAccountResult {
        platform: SwitchPlatformId, account_id: String, decoupled_proxy: bool,
        refreshed_token: bool, client_restarted: bool, warnings: Vec<String>,
        sync_results: Vec<SyncTargetResult>, status: PlatformRuntimeStatus,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct CpaImportCandidate {
        file_name: String, file_path: String, platform: SwitchPlatformId, label: String,
        email: Option<String>, account_id: Option<String>, fingerprint: String,
        action: String, existing_account_id: Option<String>,
    }
    #[derive(Clone, Debug, Deserialize)]
    struct CpaImportSelection {
        file_path: Option<String>, file_name: Option<String>,
        raw_json: Option<Value>, platform: Option<SwitchPlatformId>,
    }
    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct ImportBatchResult {
        imported: usize, updated: usize, skipped: usize,
        errors: Vec<String>, accounts: Vec<AccountSummary>,
    }
    #[derive(Clone, Debug, Deserialize)]
    struct AccountMetaPatch {
        label: Option<String>, notes: Option<Option<String>>,
        group_id: Option<Option<String>>, tags: Option<Vec<String>>,
    }
    #[derive(Clone, Debug, Deserialize)]
    struct GroupAction {
        action: String, id: Option<String>, name: Option<String>,
        color: Option<Option<String>>, order: Option<Vec<String>>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct OAuthSessionView {
        session_id: String, platform: SwitchPlatformId, flow: String, status: String,
        auth_url: Option<String>, user_code: Option<String>, verification_uri: Option<String>,
        expires_in_seconds: Option<u64>, error: Option<String>, account: Option<AccountSummary>,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct DecoupleProxyResult {
        platform: SwitchPlatformId, changed: bool, message: String, status: PlatformRuntimeStatus,
    }
    #[derive(Clone, Debug, Serialize, Deserialize)]
    struct RefreshQuotaResult {
        platform: SwitchPlatformId, updated: Vec<AccountSummary>, errors: Vec<String>,
    }
}

fn default_true() -> bool { true }

impl Default for SwitchAccountOptions {
    fn default() -> Self {
        Self {
            refresh_before_switch: true, decouple_cpa_proxy: true,
            sync_targets: Vec::new(), restart_client: false, config_directories: None,
        }
    }
}

impl ProxyInspection {
    pub(crate) fn found(mode: ProxyMode, detail: String, config_paths: Vec<String>) -> Self {
        Self { mode, detail: Some(detail), can_decouple: true, config_paths }
    }
}

impl QuotaMetric {
    pub(crate) fn from_used(
        id: impl Into<String>, label: impl Into<String>,
        used: Option<f64>, reset_at: Option<i64>, detail: Option<String>,
    ) -> Self {
        Self {
            id: id.into(), label: label.into(),
            remaining_percent: used.map(|u| (100.0 - u).clamp(0.0, 100.0)),
            used_percent: used, reset_at, detail,
        }
    }

    pub(crate) fn from_remaining(
        id: impl Into<String>, label: impl Into<String>,
        remaining: Option<f64>, reset_at: Option<i64>, detail: Option<String>,
    ) -> Self {
        Self {
            id: id.into(), label: label.into(),
            remaining_percent: remaining,
            used_percent: remaining.map(|r| (100.0 - r).clamp(0.0, 100.0)),
            reset_at, detail,
        }
    }
}

impl QuotaSnapshot {
    pub(crate) fn ok(plan: Option<String>, plan_expires_at: Option<i64>, metrics: Vec<QuotaMetric>) -> Self {
        Self { fetched_at: now_millis(), plan, plan_expires_at, metrics, error: None }
    }
}

impl AccountRecord {
    pub(crate) fn new(
        platform: SwitchPlatformId, source: AccountSource, label: String,
        email: Option<String>, account_id: Option<String>, plan_type: Option<String>,
        fingerprint: String, credentials: PlatformCredentials,
    ) -> Self {
        let now = now_millis();
        Self {
            id: uuid::Uuid::new_v4().to_string(), platform, label, email, account_id,
            plan_type, fingerprint, tags: Vec::new(), group_id: None, notes: None,
            source, created_at: now, updated_at: now, last_used_at: None, last_quota: None,
            credentials,
        }
    }

    pub(crate) fn effective_account_id(&self) -> Option<&str> {
        self.credentials.account_id.as_deref().or(self.account_id.as_deref())
    }

    pub(crate) fn to_summary(&self, active_id: Option<&str>) -> AccountSummary {
        AccountSummary {
            id: self.id.clone(), platform: self.platform, label: self.label.clone(),
            email: self.email.clone(), account_id: self.account_id.clone(),
            plan_type: self.plan_type.clone(), fingerprint: self.fingerprint.clone(),
            tags: self.tags.clone(), group_id: self.group_id.clone(), notes: self.notes.clone(),
            source: self.source.clone(), created_at: self.created_at, updated_at: self.updated_at,
            last_used_at: self.last_used_at, token_expires_at: self.credentials.expires_at,
            plan_expires_at: self.credentials.plan_expires_at.or_else(|| self.last_quota.as_ref().and_then(|q| q.plan_expires_at)),
            has_refresh_token: self.credentials.refresh_token.as_deref().is_some_and(|v| !v.trim().is_empty()),
            last_quota: self.last_quota.clone(),
            is_active: active_id.is_some_and(|id| id == self.id),
        }
    }
}

pub(crate) fn now_millis() -> i64 { chrono::Utc::now().timestamp_millis() }
pub(crate) fn now_secs() -> i64 { chrono::Utc::now().timestamp() }
pub(crate) fn normalize_epoch_secs(v: i64) -> i64 { if v > 1_000_000_000_000 { v / 1000 } else { v } }
pub(crate) fn normalize_epoch_ms(v: i64) -> i64 { if v > 1_000_000_000_000 { v } else { v * 1000 } }

pub(crate) fn token_prefix(value: Option<&str>, max: usize) -> Option<&str> {
    value.map(|s| {
        let mut end = s.len().min(max);
        while end > 0 && !s.is_char_boundary(end) { end -= 1; }
        &s[..end]
    })
}

pub(crate) fn compute_fingerprint(platform: SwitchPlatformId, parts: &[Option<&str>]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(platform.as_str().as_bytes());
    hasher.update(b":");
    for part in parts {
        if let Some(value) = part.map(str::trim).filter(|v| !v.is_empty()) {
            hasher.update(value.to_ascii_lowercase().as_bytes());
            hasher.update(b"|");
        }
    }
    hasher.finalize().iter().take(12).map(|b| format!("{b:02x}")).collect()
}
