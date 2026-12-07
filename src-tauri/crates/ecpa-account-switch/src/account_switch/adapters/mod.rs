pub(crate) mod antigravity;
pub(crate) mod claude_code;
pub(crate) mod claude_desktop;
pub(crate) mod codex;
pub(crate) mod common;
pub(crate) mod github_copilot;
pub(crate) mod grok;
pub(crate) mod kimi;
pub(crate) mod windsurf_devin;
pub(crate) mod workbuddy;
pub(crate) mod zcode;

use super::types::{AccountRecord, OAuthSessionView, QuotaSnapshot, SwitchPlatformId};
use super::vault::AccountVault;
use std::path::{Path, PathBuf};
use SwitchPlatformId::*;

pub(crate) fn is_installed(p: SwitchPlatformId, home: &Path) -> bool {
    match p {
        Codex => codex::is_installed(home),
        ClaudeCode => claude_code::is_installed(home),
        Antigravity => antigravity::is_installed(home),
        Grok => grok::is_installed(home),
        Kimi => kimi::is_installed(home),
        GithubCopilot => github_copilot::is_installed(home),
        WindsurfDevin => windsurf_devin::is_installed(home),
        Workbuddy | WorkbuddyAi => workbuddy::is_installed(p, home),
        Zcode => zcode::is_installed(home),
        ClaudeDesktop => claude_desktop::is_installed(home),
    }
}

pub(crate) fn read_local_preview(p: SwitchPlatformId, home: &Path) -> Result<Option<AccountRecord>, String> {
    match p {
        Codex => codex::read_local_account(home),
        ClaudeCode => claude_code::read_local_account(home),
        Antigravity => antigravity::read_local_account(home),
        Grok => grok::read_local_account(home),
        Kimi => kimi::read_local_account(home),
        GithubCopilot => github_copilot::read_local_account(home),
        WindsurfDevin => windsurf_devin::read_local_account(home),
        Workbuddy | WorkbuddyAi => workbuddy::read_local_account(p, home),
        Zcode => zcode::read_local_account(home),
        ClaudeDesktop => claude_desktop::read_local_preview(home),
    }
}

pub(crate) fn import_local_account(p: SwitchPlatformId, home: &Path, vault: &AccountVault) -> Result<(AccountRecord, bool), String> {
    let record = if p == ClaudeDesktop {
        claude_desktop::capture_local_snapshot(home, vault)?
    } else {
        read_local_preview(p, home)?.ok_or_else(|| format!("No local logged-in account detected for {}", p.display_name()))?
    };
    vault.upsert_record(record)
}

pub(crate) fn apply_account(p: SwitchPlatformId, home: &Path, vault: &AccountVault, record: &AccountRecord) -> Result<(), String> {
    match p {
        Codex => codex::apply_account(home, record),
        ClaudeCode => claude_code::apply_account(home, record),
        Antigravity => antigravity::apply_account(home, record),
        Grok => grok::apply_account(home, record),
        Kimi => kimi::apply_account(home, record),
        GithubCopilot => github_copilot::apply_account(home, record),
        WindsurfDevin => windsurf_devin::apply_account(home, record),
        Workbuddy | WorkbuddyAi => workbuddy::apply_account(p, home, record),
        Zcode => zcode::apply_account(home, record),
        ClaudeDesktop => claude_desktop::apply_account(home, vault, record),
    }
}

pub(crate) async fn refresh_if_needed(record: &mut AccountRecord, force: bool, proxy: Option<&str>) -> Result<bool, String> {
    match record.platform {
        Codex => codex::refresh_if_needed(record, force, proxy).await,
        ClaudeCode => claude_code::refresh_if_needed(record, force, proxy).await,
        Antigravity => antigravity::refresh_if_needed(record, force, proxy).await,
        Grok => grok::refresh_if_needed(record, force, proxy).await,
        Kimi => kimi::refresh_if_needed(record, force, proxy).await,
        _ => Ok(false),
    }
}

pub(crate) async fn fetch_quota(record: &AccountRecord, proxy: Option<&str>) -> Result<QuotaSnapshot, String> {
    match record.platform {
        Codex => codex::fetch_quota(record, proxy).await,
        ClaudeCode => claude_code::fetch_quota(record, proxy).await,
        Antigravity => antigravity::fetch_quota(record, proxy).await,
        Grok => grok::fetch_quota(record, proxy).await,
        Kimi => kimi::fetch_quota(record, proxy).await,
        GithubCopilot => github_copilot::fetch_quota(record, proxy).await,
        WindsurfDevin => windsurf_devin::fetch_quota(record, proxy).await,
        Workbuddy | WorkbuddyAi => Ok(common::static_quota_snapshot(record, record.plan_type.clone().or_else(|| Some("Active".into())))),
        Zcode => Ok(common::static_quota_snapshot(record, record.credentials.provider_region.clone().or_else(|| record.plan_type.clone()))),
        ClaudeDesktop => Ok(common::static_quota_snapshot(record, record.plan_type.clone().or_else(|| Some("Desktop Snapshot".into())))),
    }
}

pub(crate) async fn start_oauth_login(p: SwitchPlatformId, vault_root: PathBuf, proxy: Option<String>) -> Result<OAuthSessionView, String> {
    match p {
        Codex => codex::start_oauth_login(vault_root, proxy).await,
        ClaudeCode => claude_code::start_oauth_login(vault_root, proxy).await,
        Grok => grok::start_oauth_login(vault_root, proxy).await,
        Kimi => kimi::start_oauth_login(vault_root, proxy).await,
        GithubCopilot => github_copilot::start_oauth_login(vault_root, proxy).await,
        other => Err(format!(
            "Interactive OAuth login is not required for {}; capture your local logged-in client session or import JSON instead.",
            other.display_name()
        )),
    }
}
