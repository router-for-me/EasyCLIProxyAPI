pub(crate) mod crypto;
pub(crate) mod protocol;
pub(crate) mod service;
pub(crate) mod snapshot;
pub(crate) mod storage;
pub(crate) mod url;

#[cfg(test)]
mod tests;

pub use service::{
    start_ranking_sync, stop_ranking_sync, RankingAvatarDto, RankingCompleteOutcomeDto,
    RankingLeaderboardEntryDto, RankingLeaderboardResponseDto, RankingPreviewSnapshotDto,
    RankingState, RankingStatusDto, RankingStatusUpdatedEvent, RankingSyncResultDto,
};
pub use service::wake_ranking_sync;

use service::{emit_ranking_status_updated, resolve_runtime_context, SyncOptions};

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_ranking_status(
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
    refresh: Option<bool>,
) -> Result<RankingStatusDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    ranking
        .engine
        .get_status_with_refresh(&ctx, refresh.unwrap_or(false))
        .await
        .map_err(|err| err.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_ranking_leaderboard(
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
    board: Option<String>,
    period: Option<String>,
    refresh: Option<bool>,
) -> Result<RankingLeaderboardResponseDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    ranking
        .engine
        .get_leaderboard(
            &ctx,
            board.as_deref(),
            period.as_deref(),
            refresh.unwrap_or(false),
        )
        .await
        .map_err(|err| err.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_ranking_avatar(
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
    avatar_id: Option<String>,
    github_avatar_url: Option<String>,
) -> Result<RankingAvatarDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    ranking
        .engine
        .get_avatar_data_url(&ctx, avatar_id.as_deref(), github_avatar_url.as_deref())
        .await
        .map_err(|err| err.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_ranking_preview(
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
    day: Option<String>,
) -> Result<RankingPreviewSnapshotDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    let engine = ranking.engine.clone();
    ecpa_core::runtime::async_runtime::spawn_blocking(move || {
        engine.preview_day(&ctx, day.as_deref())
    })
    .await
    .map_err(|err| format!("Ranking preview task failed: {err}"))?
    .map_err(|err| err.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn update_ranking_settings(
    app: ecpa_core::runtime::AppHandle,
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
    reporting_enabled: Option<bool>,
    sync_interval_seconds: Option<i64>,
    config_revision: Option<i64>,
) -> Result<RankingStatusDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    let status = ranking
        .engine
        .update_settings(&ctx, reporting_enabled, sync_interval_seconds, config_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    emit_ranking_status_updated(
        &app,
        RankingStatusUpdatedEvent {
            synced_days: Vec::new(),
            failed_days: Vec::new(),
            leaderboard_dirty: false,
        },
    );
    Ok(status)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn start_ranking_registration(
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
) -> Result<RankingStatusDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    ranking
        .engine
        .start_registration(&ctx)
        .await
        .map_err(|err| err.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn complete_ranking_registration(
    app: ecpa_core::runtime::AppHandle,
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
) -> Result<RankingCompleteOutcomeDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    let outcome = ranking
        .engine
        .complete_registration(&ctx)
        .await
        .map_err(|err| err.to_rpc_string())?;
    if outcome.outcome == "completed" {
        emit_ranking_status_updated(
            &app,
            RankingStatusUpdatedEvent {
                synced_days: Vec::new(),
                failed_days: Vec::new(),
                leaderboard_dirty: true,
            },
        );
    }
    Ok(outcome)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn cancel_ranking_pending_registration(
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
) -> Result<RankingStatusDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    ranking
        .engine
        .cancel_pending_registration(&ctx)
        .await
        .map_err(|err| err.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn sync_ranking_now(
    app: ecpa_core::runtime::AppHandle,
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
    force_conflict_override: Option<bool>,
    target_day: Option<String>,
) -> Result<RankingSyncResultDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    let result = ranking
        .engine
        .sync_now(
            &ctx,
            SyncOptions {
                manual: true,
                force_conflict_override: force_conflict_override.unwrap_or(false),
                target_day,
            },
        )
        .await
        .map_err(|err| err.to_rpc_string())?;
    emit_ranking_status_updated(
        &app,
        RankingStatusUpdatedEvent {
            synced_days: result.synced_days.clone(),
            failed_days: result.failed_days.clone(),
            leaderboard_dirty: !result.synced_days.is_empty(),
        },
    );
    Ok(result)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn withdraw_ranking(
    app: ecpa_core::runtime::AppHandle,
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
) -> Result<RankingStatusDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    let status = ranking
        .engine
        .withdraw(&ctx)
        .await
        .map_err(|err| err.to_rpc_string())?;
    emit_ranking_status_updated(
        &app,
        RankingStatusUpdatedEvent {
            synced_days: Vec::new(),
            failed_days: Vec::new(),
            leaderboard_dirty: true,
        },
    );
    Ok(status)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn reset_ranking_local(
    app: ecpa_core::runtime::AppHandle,
    ranking: ecpa_core::runtime::State<'_, RankingState>,
    remote: ecpa_core::runtime::State<'_, ecpa_core::remote_cpa::RemoteCpaState>,
    gui_config: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
    target_revision: Option<u32>,
) -> Result<RankingStatusDto, String> {
    let ctx = resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision)
        .await
        .map_err(|err| err.to_rpc_string())?;
    let status = ranking
        .engine
        .reset_local(&ctx)
        .await
        .map_err(|err| err.to_rpc_string())?;
    emit_ranking_status_updated(
        &app,
        RankingStatusUpdatedEvent {
            synced_days: Vec::new(),
            failed_days: Vec::new(),
            leaderboard_dirty: true,
        },
    );
    Ok(status)
}

struct RankingLifecycleHooks;

impl ecpa_core::runtime::RankingHooks for RankingLifecycleHooks {
    fn wake_sync(&self, app: &ecpa_core::runtime::AppHandle) {
        wake_ranking_sync(app);
    }
}

pub fn register_lifecycle_hooks(app: &ecpa_core::runtime::AppHandle) {
    app.manage(ecpa_core::runtime::RegisteredRankingHooks(std::sync::Arc::new(
        RankingLifecycleHooks,
    )));
}
