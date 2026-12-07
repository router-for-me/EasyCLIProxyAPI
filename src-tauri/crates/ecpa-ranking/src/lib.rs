pub(crate) mod crypto;
pub(crate) mod protocol;
pub(crate) mod service;
pub(crate) mod snapshot;
pub(crate) mod storage;
pub(crate) mod url;

#[cfg(test)]
mod tests;

pub use service::{
    start_ranking_sync, stop_ranking_sync, wake_ranking_sync, RankingAvatarDto,
    RankingCompleteOutcomeDto, RankingLeaderboardEntryDto, RankingLeaderboardResponseDto,
    RankingPreviewSnapshotDto, RankingState, RankingStatusDto, RankingStatusUpdatedEvent,
    RankingSyncResultDto,
};

use ecpa_core::{remote_cpa::RemoteCpaState, runtime, GuiConfigState};
use service::{emit_ranking_status_updated, resolve_runtime_context, RankingRuntimeContext, SyncOptions};

async fn ctx_for(
    remote: &runtime::State<'_, RemoteCpaState>,
    gui_config: &runtime::State<'_, GuiConfigState>,
    target_revision: Option<u32>,
) -> Result<RankingRuntimeContext, String> {
    resolve_runtime_context(remote.inner(), gui_config.inner(), target_revision).await.map_err(|e| e.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_ranking_status(
    ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>, refresh: Option<bool>,
) -> Result<RankingStatusDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    ranking.engine.get_status_with_refresh(&ctx, refresh.unwrap_or(false)).await.map_err(|e| e.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_ranking_leaderboard(
    ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
    board: Option<String>, period: Option<String>, refresh: Option<bool>,
) -> Result<RankingLeaderboardResponseDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    ranking.engine.get_leaderboard(&ctx, board.as_deref(), period.as_deref(), refresh.unwrap_or(false)).await.map_err(|e| e.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_ranking_avatar(
    ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
    avatar_id: Option<String>, github_avatar_url: Option<String>,
) -> Result<RankingAvatarDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    ranking.engine.get_avatar_data_url(&ctx, avatar_id.as_deref(), github_avatar_url.as_deref()).await.map_err(|e| e.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_ranking_preview(
    ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>, day: Option<String>,
) -> Result<RankingPreviewSnapshotDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    let engine = ranking.engine.clone();
    runtime::async_runtime::spawn_blocking(move || engine.preview_day(&ctx, day.as_deref()))
        .await.map_err(|e| format!("Ranking preview task failed: {e}"))?.map_err(|e| e.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn update_ranking_settings(
    app: runtime::AppHandle, ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
    reporting_enabled: Option<bool>, sync_interval_seconds: Option<i64>, config_revision: Option<i64>,
) -> Result<RankingStatusDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    let status = ranking.engine.update_settings(&ctx, reporting_enabled, sync_interval_seconds, config_revision).await.map_err(|e| e.to_rpc_string())?;
    emit_ranking_status_updated(&app, RankingStatusUpdatedEvent::dirty(false));
    Ok(status)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn start_ranking_registration(
    ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
) -> Result<RankingStatusDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    ranking.engine.start_registration(&ctx).await.map_err(|e| e.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn complete_ranking_registration(
    app: runtime::AppHandle, ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
) -> Result<RankingCompleteOutcomeDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    let outcome = ranking.engine.complete_registration(&ctx).await.map_err(|e| e.to_rpc_string())?;
    if outcome.outcome == "completed" {
        emit_ranking_status_updated(&app, RankingStatusUpdatedEvent::dirty(true));
    }
    Ok(outcome)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn cancel_ranking_pending_registration(
    ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
) -> Result<RankingStatusDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    ranking.engine.cancel_pending_registration(&ctx).await.map_err(|e| e.to_rpc_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn sync_ranking_now(
    app: runtime::AppHandle, ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
    force_conflict_override: Option<bool>, target_day: Option<String>,
) -> Result<RankingSyncResultDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    let result = ranking.engine.sync_now(&ctx, SyncOptions {
        manual: true, force_conflict_override: force_conflict_override.unwrap_or(false), target_day,
    }).await.map_err(|e| e.to_rpc_string())?;
    emit_ranking_status_updated(&app, RankingStatusUpdatedEvent {
        synced_days: result.synced_days.clone(), failed_days: result.failed_days.clone(),
        leaderboard_dirty: !result.synced_days.is_empty(),
    });
    Ok(result)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn withdraw_ranking(
    app: runtime::AppHandle, ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
) -> Result<RankingStatusDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    let status = ranking.engine.withdraw(&ctx).await.map_err(|e| e.to_rpc_string())?;
    emit_ranking_status_updated(&app, RankingStatusUpdatedEvent::dirty(true));
    Ok(status)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn reset_ranking_local(
    app: runtime::AppHandle, ranking: runtime::State<'_, RankingState>, remote: runtime::State<'_, RemoteCpaState>,
    gui_config: runtime::State<'_, GuiConfigState>, target_revision: Option<u32>,
) -> Result<RankingStatusDto, String> {
    let ctx = ctx_for(&remote, &gui_config, target_revision).await?;
    let status = ranking.engine.reset_local(&ctx).await.map_err(|e| e.to_rpc_string())?;
    emit_ranking_status_updated(&app, RankingStatusUpdatedEvent::dirty(true));
    Ok(status)
}

struct RankingLifecycleHooks;
impl runtime::RankingHooks for RankingLifecycleHooks {
    fn wake_sync(&self, app: &runtime::AppHandle) { wake_ranking_sync(app); }
}

pub fn register_lifecycle_hooks(app: &runtime::AppHandle) {
    app.manage(runtime::RegisteredRankingHooks(std::sync::Arc::new(RankingLifecycleHooks)));
}
