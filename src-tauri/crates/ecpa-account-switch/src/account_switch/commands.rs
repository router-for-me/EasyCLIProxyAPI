use super::adapters;
use super::adapters::common::preview_from_record;
use super::cpa_import::{
    export_json_payload, import_cpa_selections, import_json_payload, preview_cpa_oauth_dir,
    resolve_local_cpa_oauth_dir,
};
use super::oauth_server::{cancel_session, get_session_view};
use super::process_control::{
    detect_all_running_pids, detect_running_pids, restart_platform_client, stop_client_processes,
};
use super::proxy_guard::{decouple_platform_proxy, inspect_platform_proxy};
use super::sync::{inspect_sync_targets, run_sync_targets};
use super::types::{
    now_millis, AccountGroup, AccountMetaPatch, AccountRecord, AccountSummary,
    AccountSwitchCatalog, CpaImportCandidate, CpaImportSelection, DecoupleProxyResult, GroupAction,
    ImportBatchResult, OAuthSessionView, PlatformAccountsPayload, PlatformRuntimeStatus, ProxyMode,
    QuotaSnapshot, RefreshQuotaResult, SwitchAccountOptions, SwitchAccountResult, SwitchPlatformId,
};
use super::vault::AccountVault;
use ecpa_core::agent_shared::{
    validate_agent_config_directories, AgentConfigDirectories, AGENT_CONFIG_DIRECTORIES,
};
use ecpa_core::core_config::effective_agent_api_key;
use ecpa_core::runtime::{AppHandle, State};
use ecpa_core::{AgentConfigStatusCache, GuiConfigState};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

const QUOTA_REFRESH_CONCURRENCY: usize = 12;

fn resolve_home(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().home_dir().map_err(|e| format!("Failed to resolve user home directory: {e}"))
}

fn cpa_config_tuple(state: &State<'_, GuiConfigState>) -> Result<(u16, String, Option<String>), String> {
    let c = state.snapshot()?;
    let key = effective_agent_api_key(&c).to_string();
    let proxy = (!c.proxy_url.trim().is_empty()).then_some(c.proxy_url);
    Ok((c.port, key, proxy))
}

async fn run_blocking<T: Send + 'static>(
    label: &'static str, f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| format!("{label} failed: {e}"))?
}

async fn run_vault_blocking<T: Send + 'static>(
    label: &'static str, dirs: Option<AgentConfigDirectories>,
    f: impl FnOnce(&AccountVault) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let dirs = validate_agent_config_directories(dirs)?;
    run_blocking(label, move || AGENT_CONFIG_DIRECTORIES.sync_scope(dirs, || f(&AccountVault::open_default()?))).await
}

fn assemble_platform_status(
    platform: SwitchPlatformId, home: &Path, cpa_port: u16, cpa_api_key: &str,
    records: &[AccountRecord], active_id: Option<String>, running_pids: Vec<u32>,
) -> PlatformRuntimeStatus {
    let local_preview = preview_from_record(adapters::read_local_preview(platform, home).ok().flatten(), records);
    PlatformRuntimeStatus {
        platform, category: platform.category(), display_name: platform.display_name().to_string(),
        installed: adapters::is_installed(platform, home), running: !running_pids.is_empty(), running_pids,
        proxy: inspect_platform_proxy(platform, home, cpa_port, cpa_api_key),
        active_account_id: active_id.or_else(|| local_preview.matched_account_id.clone()),
        local_credential: local_preview, account_count: records.len(),
        supports_oauth: platform.supports_oauth(), supports_cpa_import: platform.supports_cpa_import(),
        supports_client_restart: platform.supports_client_restart(),
        sync_targets: inspect_sync_targets(platform, home),
    }
}

fn build_platform_status_and_records(
    vault: &AccountVault, platform: SwitchPlatformId, home: &Path, cpa_port: u16, cpa_api_key: &str,
) -> Result<(PlatformRuntimeStatus, Vec<AccountRecord>), String> {
    let records = vault.list_records(platform)?;
    let status = assemble_platform_status(
        platform, home, cpa_port, cpa_api_key, &records,
        vault.get_active_account_id(platform)?, detect_running_pids(platform),
    );
    Ok((status, records))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_get_catalog(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AccountSwitchCatalog, String> {
    let home = resolve_home(&app)?;
    let (port, api_key, _) = cpa_config_tuple(&gui_config_state)?;
    run_vault_blocking("Catalog load task", config_directories, move |vault| {
        let mut all_pids = detect_all_running_pids();
        let mut actives = vault.get_all_active_account_ids()?;
        let mut platforms = Vec::with_capacity(SwitchPlatformId::ALL.len());
        for platform in SwitchPlatformId::ALL {
            let records = vault.list_records(platform)?;
            platforms.push(assemble_platform_status(
                platform, &home, port, &api_key, &records,
                actives.remove(platform.as_str()), all_pids.remove(&platform).unwrap_or_default(),
            ));
        }
        Ok(AccountSwitchCatalog {
            vault_dir: vault.root_dir().to_string_lossy().into_owned(),
            platforms, groups: vault.list_groups()?,
        })
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_list_accounts(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
    platform: String, config_directories: Option<AgentConfigDirectories>,
) -> Result<PlatformAccountsPayload, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    let home = resolve_home(&app)?;
    let (port, api_key, _) = cpa_config_tuple(&gui_config_state)?;
    run_vault_blocking("Account list task", config_directories, move |vault| {
        let (status, records) = build_platform_status_and_records(vault, platform, &home, port, &api_key)?;
        let accounts = records.iter().map(|r| r.to_summary(status.active_account_id.as_deref())).collect();
        Ok(PlatformAccountsPayload { platform, status, accounts, groups: vault.list_groups()? })
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_inspect_platform(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
    platform: String, config_directories: Option<AgentConfigDirectories>,
) -> Result<PlatformRuntimeStatus, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    let home = resolve_home(&app)?;
    let (port, api_key, _) = cpa_config_tuple(&gui_config_state)?;
    run_vault_blocking("Platform inspection", config_directories, move |vault| {
        Ok(build_platform_status_and_records(vault, platform, &home, port, &api_key)?.0)
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_import_local(
    app: AppHandle, platform: String, config_directories: Option<AgentConfigDirectories>,
) -> Result<AccountSummary, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    let home = resolve_home(&app)?;
    run_vault_blocking("Local import task", config_directories, move |vault| {
        let (saved, _) = adapters::import_local_account(platform, &home, vault)?;
        Ok(saved.to_summary(vault.get_active_account_id(platform)?.as_deref()))
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_preview_cpa_oauth(platform: Option<String>) -> Result<Vec<CpaImportCandidate>, String> {
    let filter = platform.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(SwitchPlatformId::parse).transpose()?;
    run_blocking("CPA oauth preview", move || preview_cpa_oauth_dir(&AccountVault::open_default()?, &resolve_local_cpa_oauth_dir()?, filter)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_import_cpa_oauth(entries: Vec<CpaImportSelection>) -> Result<ImportBatchResult, String> {
    run_blocking("CPA oauth import", move || import_cpa_selections(&AccountVault::open_default()?, entries)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_import_json(platform: String, payload: String) -> Result<ImportBatchResult, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    run_blocking("JSON import", move || import_json_payload(&AccountVault::open_default()?, platform, &payload)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_export_json(platform: String, account_ids: Option<Vec<String>>) -> Result<String, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    run_blocking("JSON export", move || export_json_payload(&AccountVault::open_default()?, platform, account_ids)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_oauth_start(gui_config_state: State<'_, GuiConfigState>, platform: String) -> Result<OAuthSessionView, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    let vault_root = ecpa_core::core_base_dir()?.join("account-switch");
    let proxy_url = gui_config_state.snapshot().ok().and_then(|c| (!c.proxy_url.trim().is_empty()).then_some(c.proxy_url));
    adapters::start_oauth_login(platform, vault_root, proxy_url).await
}

#[ecpa_macros::ecpa_command]
pub(crate) fn account_switch_oauth_poll(session_id: String) -> Result<OAuthSessionView, String> {
    get_session_view(&session_id)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn account_switch_oauth_cancel(session_id: String) -> Result<OAuthSessionView, String> {
    cancel_session(&session_id)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_decouple_proxy(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
    platform: String, config_directories: Option<AgentConfigDirectories>,
) -> Result<DecoupleProxyResult, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    let home = resolve_home(&app)?;
    let (port, api_key, _) = cpa_config_tuple(&gui_config_state)?;
    let app_handle = app.clone();
    run_vault_blocking("Proxy decouple task", config_directories, move |vault| {
        let (changed, message) = decouple_platform_proxy(platform, &home, port)?;
        if changed { let _ = app_handle.state::<AgentConfigStatusCache>().clear(); }
        let (status, _) = build_platform_status_and_records(vault, platform, &home, port, &api_key)?;
        Ok(DecoupleProxyResult { platform, changed, message, status })
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_switch_account(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
    platform: String, account_id: String, options: Option<SwitchAccountOptions>,
) -> Result<SwitchAccountResult, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    let opts = options.unwrap_or_default();
    let home = resolve_home(&app)?;
    let (port, api_key, proxy_url) = cpa_config_tuple(&gui_config_state)?;

    let mut record = run_blocking("Load account", move || {
        AccountVault::open_default()?.load_record(platform, &account_id)?
            .ok_or_else(|| format!("Account not found: {account_id}"))
    })
    .await?;

    let (mut warnings, mut refreshed_token) = (Vec::new(), false);
    if opts.refresh_before_switch {
        match adapters::refresh_if_needed(&mut record, false, proxy_url.as_deref()).await {
            Ok(true) => refreshed_token = true,
            Ok(false) => {}
            Err(err) => warnings.push(format!("Token auto-refresh skipped due to error (proceeding with stored token): {err}")),
        }
    }

    let app_handle = app.clone();
    run_vault_blocking("Account switch task", opts.config_directories, move |vault| {
        let mut decoupled_proxy = false;
        if opts.decouple_cpa_proxy && inspect_platform_proxy(platform, &home, port, &api_key).mode == ProxyMode::CpaProxy {
            match decouple_platform_proxy(platform, &home, port) {
                Ok((changed, _)) => {
                    decoupled_proxy = changed;
                    if changed { let _ = app_handle.state::<AgentConfigStatusCache>().clear(); }
                }
                Err(err) => warnings.push(format!("Failed to decouple CPA proxy: {err}")),
            }
        }
        if platform == SwitchPlatformId::ClaudeDesktop && !detect_running_pids(platform).is_empty() {
            let _ = stop_client_processes(platform);
        }
        adapters::apply_account(platform, &home, vault, &record)?;
        record.last_used_at = Some(now_millis());
        let saved = vault.save_record(record)?;
        vault.set_active_account_id(platform, &saved.id, decoupled_proxy)?;
        let sync_results = if opts.sync_targets.is_empty() { Vec::new() } else { run_sync_targets(&saved, &opts.sync_targets, &home) };
        let mut client_restarted = false;
        if opts.restart_client && platform.supports_client_restart() {
            match restart_platform_client(&app_handle, platform) {
                Ok(restarted) => client_restarted = restarted,
                Err(err) => warnings.push(format!("Client restart warning: {err}")),
            }
        }
        let (status, _) = build_platform_status_and_records(vault, platform, &home, port, &api_key)?;
        Ok(SwitchAccountResult {
            platform, account_id: saved.id, decoupled_proxy, refreshed_token,
            client_restarted, warnings, sync_results, status,
        })
    })
    .await
}

pub(crate) async fn refresh_quota_concurrent<F, Fut>(
    records: Vec<AccountRecord>, concurrency: usize, fetch_one: F,
) -> Vec<(AccountRecord, Option<String>)>
where
    F: Fn(AccountRecord) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = (AccountRecord, Result<QuotaSnapshot, String>)> + Send + 'static,
{
    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    let fetch_one = Arc::new(fetch_one);
    let mut set = JoinSet::new();
    let count = records.len();
    for (idx, record) in records.into_iter().enumerate() {
        let (sem, fetch_one) = (Arc::clone(&sem), Arc::clone(&fetch_one));
        set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let (mut record, res) = fetch_one(record).await;
            let err = match res {
                Ok(quota) => { AccountVault::apply_quota_to_record(&mut record, quota); None }
                Err(err) => {
                    let msg = format!("{}: {err}", record.label);
                    let failed = QuotaSnapshot {
                        fetched_at: now_millis(), plan: record.plan_type.clone(),
                        plan_expires_at: record.credentials.plan_expires_at,
                        metrics: record.last_quota.as_ref().map(|q| q.metrics.clone()).unwrap_or_default(),
                        error: Some(err),
                    };
                    AccountVault::apply_quota_to_record(&mut record, failed);
                    Some(msg)
                }
            };
            (idx, record, err)
        });
    }
    let mut ordered = Vec::with_capacity(count);
    while let Some(Ok(item)) = set.join_next().await { ordered.push(item); }
    ordered.sort_by_key(|(idx, _, _)| *idx);
    ordered.into_iter().map(|(_, rec, err)| (rec, err)).collect()
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_refresh_quota(
    gui_config_state: State<'_, GuiConfigState>, platform: String, account_ids: Option<Vec<String>>,
) -> Result<RefreshQuotaResult, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    let proxy_url = gui_config_state.snapshot().ok().and_then(|c| (!c.proxy_url.trim().is_empty()).then_some(c.proxy_url));
    let (active_id, records) = run_blocking("Load quota targets", move || {
        let vault = AccountVault::open_default()?;
        let active_id = vault.get_active_account_id(platform)?;
        let mut records = vault.list_records(platform)?;
        if let Some(ids) = account_ids.filter(|l| !l.is_empty()) {
            records.retain(|rec| ids.iter().any(|id| id == &rec.id));
        }
        Ok((active_id, records))
    })
    .await?;
    if records.is_empty() {
        return Ok(RefreshQuotaResult { platform, updated: Vec::new(), errors: Vec::new() });
    }
    let proxy = Arc::new(proxy_url);
    let results = refresh_quota_concurrent(records, QUOTA_REFRESH_CONCURRENCY, move |mut record| {
        let proxy = Arc::clone(&proxy);
        async move {
            let _ = adapters::refresh_if_needed(&mut record, false, proxy.as_deref()).await;
            let res = adapters::fetch_quota(&record, proxy.as_deref()).await;
            (record, res)
        }
    })
    .await;
    let (to_save, mut errors): (Vec<_>, Vec<_>) = results.into_iter().fold((Vec::new(), Vec::new()), |(mut r, mut e), (rec, err)| {
        if let Some(err) = err { e.push(err); }
        r.push(rec);
        (r, e)
    });
    let (updated, save_errors) = run_blocking("Persist refreshed quotas", move || {
        let vault = AccountVault::open_default()?;
        let labels: Vec<String> = to_save.iter().map(|r| r.label.clone()).collect();
        let (mut updated, mut save_errs) = (Vec::with_capacity(labels.len()), Vec::new());
        for (label, outcome) in labels.into_iter().zip(vault.save_records_batch(to_save)?) {
            match outcome {
                Ok(saved) => updated.push(saved.to_summary(active_id.as_deref())),
                Err(err) => save_errs.push(format!("{label}: {err}")),
            }
        }
        Ok((updated, save_errs))
    })
    .await?;
    errors.extend(save_errors);
    Ok(RefreshQuotaResult { platform, updated, errors })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn account_switch_update_account_meta(platform: String, account_id: String, patch: AccountMetaPatch) -> Result<AccountSummary, String> {
    AccountVault::open_default()?.update_meta(SwitchPlatformId::parse(&platform)?, &account_id, patch)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn account_switch_delete_accounts(platform: String, account_ids: Vec<String>) -> Result<usize, String> {
    AccountVault::open_default()?.delete_accounts(SwitchPlatformId::parse(&platform)?, &account_ids)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn account_switch_manage_groups(action: GroupAction) -> Result<Vec<AccountGroup>, String> {
    AccountVault::open_default()?.manage_groups(action)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn account_switch_restart_client(app: AppHandle, platform: String) -> Result<bool, String> {
    let platform = SwitchPlatformId::parse(&platform)?;
    run_blocking("Client restart task", move || restart_platform_client(&app, platform)).await
}
