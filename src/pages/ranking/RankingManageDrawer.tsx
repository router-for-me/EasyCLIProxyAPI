import { Fragment, useEffect, useId, useState } from 'react';
import { copyTextToClipboard } from '../../services/clipboard';
import {
  Ban,
  Clock,
  Copy,
  ExternalLink,
  Eye,
  RefreshCw,
  RotateCcw,
  Upload,
} from 'lucide-react';
import { publishGlobalNotice } from '../../appNotice';
import { Badge } from '../../components/Badge';
import { Button, IconButton } from '../../components/Button';
import { useGlobalConfirmation } from '../../components/ConfirmationDialog';
import { Dialog } from '../../components/Dialog';
import { Notice } from '../../components/Notice';
import { Switch } from '../../components/Switch';
import { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import { openExternalUrl } from '../../services/appSettings';
import {
  resetRankingLocal,
  syncRankingNow,
  withdrawRanking,
} from '../../services/ranking';
import {
  describeRankingSyncInterval,
  formatCompactServerId,
  formatLocalMonthDayTime,
  formatRankingCount,
  normalizeRankingSyncIntervalSeconds,
  parseRankingRpcError,
  rankingDayTone,
  rankingParticipationTone,
  type RankingDaySyncStatus,
  type RankingStatus,
} from '../../types/ranking';
import { RankingAvatar } from './RankingAvatar';
import { RankingIntervalEditor } from './RankingIntervalEditor';
import { GithubMark } from './RankingMark';
import { RankingPreviewModal } from './RankingPreviewModal';

export interface RankingManageDrawerProps {
  open: boolean;
  status: RankingStatus;
  togglingReporting: boolean;
  onToggleReporting: (enabled: boolean) => Promise<void> | void;
  onUpdateSyncInterval: (syncIntervalSeconds: number) => Promise<void> | void;
  onClose: () => void;
  onStatusUpdated: (next: RankingStatus) => void;
  onLeaderboardDirty: () => void;
  onOpenSyncModal: () => void;
}

export function RankingManageDrawer({
  open,
  status,
  togglingReporting,
  onToggleReporting,
  onUpdateSyncInterval,
  onClose,
  onStatusUpdated,
  onLeaderboardDirty,
  onOpenSyncModal,
}: RankingManageDrawerProps) {
  const { t, locale } = useI18n();
  const askConfirmation = useGlobalConfirmation();
  const scheduleSwitchId = useId();
  const scheduleDescId = useId();
  const [isPreviewOpen, setIsPreviewOpen] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [withdrawing, setWithdrawing] = useState(false);
  const [resetting, setResetting] = useState(false);

  const savedIntervalSeconds = normalizeRankingSyncIntervalSeconds(status.sync_interval_seconds);

  useEffect(() => {
    if (!open) setIsPreviewOpen(false);
  }, [open]);

  if (!open) return null;

  const savedIntervalDesc = describeRankingSyncInterval(savedIntervalSeconds);
  const savedIntervalText = t(savedIntervalDesc.key as MessageKey, savedIntervalDesc.params);
  const canResetBinding = status.has_credential || status.participation_state === 'service_url_mismatch';
  const canToggleReporting = status.participation_state === 'active' || status.participation_state === 'paused';
  const canWithdraw = status.has_credential && status.participation_state !== 'withdrawn';
  const canSync = status.has_credential
    && Boolean(status.client_id)
    && status.usage_ingest_active
    && (
      status.participation_state === 'active'
      || status.participation_state === 'paused'
      || status.participation_state === 'disabled'
    );
  const canSyncProfile = status.has_credential && status.participation_state !== 'disabled';
  const fullServerId = status.cpa_server_id || status.bound_server_id || '';

  const copyText = (text: string) => {
    void copyTextToClipboard(text)
      .then(() => {
        publishGlobalNotice(t('ranking.toast.copied'), 'info');
      })
      .catch(() => {
        publishGlobalNotice(t('common.copyFailed'), 'error');
      });
  };

  const handleSync = async (payload?: { forceConflictOverride?: boolean; targetDay?: string }) => {
    setSyncing(true);
    try {
      const res = await syncRankingNow(payload);
      onStatusUpdated(res.status);
      onLeaderboardDirty();
      if (res.failed_days.length > 0) {
        publishGlobalNotice(res.status.last_error_message || t('ranking.day_status.error'), 'error');
      } else if (res.synced_days.length > 0) {
        publishGlobalNotice(t('ranking.toast.synced'), 'success');
      } else {
        publishGlobalNotice(t('ranking.toast.synced_noop'), 'info');
      }
    } catch (err) {
      publishGlobalNotice(parseRankingRpcError(err).message, 'error');
    } finally {
      setSyncing(false);
    }
  };

  const handleForceOverwrite = (utcDay: string) => {
    void askConfirmation({
      title: t('ranking.drawer.force_sync_confirm_title'),
      message: t('ranking.drawer.force_sync_confirm_desc'),
      confirmText: t('ranking.action.force_sync'),
      onConfirm: () => handleSync({ forceConflictOverride: true, targetDay: utcDay }),
    });
  };

  const handleWithdraw = () => {
    void askConfirmation({
      title: t('ranking.drawer.withdraw_confirm_title'),
      message: t('ranking.drawer.withdraw_confirm_desc'),
      confirmText: t('ranking.action.withdraw'),
      variant: 'danger',
      onConfirm: async () => {
        setWithdrawing(true);
        try {
          const next = await withdrawRanking();
          onStatusUpdated(next);
          onLeaderboardDirty();
          publishGlobalNotice(t('ranking.toast.withdrawn'), 'success');
        } finally {
          setWithdrawing(false);
        }
      },
    });
  };

  const handleReset = () => {
    void askConfirmation({
      title: t('ranking.drawer.reset_confirm_title'),
      message: t('ranking.drawer.reset_confirm_desc'),
      confirmText: t('ranking.action.reset'),
      variant: 'danger',
      onConfirm: async () => {
        setResetting(true);
        try {
          const next = await resetRankingLocal();
          onStatusUpdated(next);
          onLeaderboardDirty();
          publishGlobalNotice(t('ranking.toast.reset'), 'success');
          onClose();
        } finally {
          setResetting(false);
        }
      },
    });
  };

  const renderDay = (label: string, day: RankingDaySyncStatus) => {
    const dayStatusKey: MessageKey =
      day.status === 'idle' && !status.reporting_enabled && day.committed_revision === 0
        ? 'ranking.day_status.unreported'
        : (`ranking.day_status.${day.status}` as MessageKey);
    return (
      <Fragment key={day.utc_day}>
        <div role="row" className="ranking-day-row" data-testid={`ranking-day-${day.utc_day}`}>
          <span role="cell" className="ranking-day-name">
            <span>{label}</span>
            <span className="ranking-day-date">{day.utc_day}</span>
          </span>
          <span
            role="cell"
            className="ranking-day-num"
            title={t('ranking.strip.today_requests', { requests: day.local_requests.toLocaleString('en-US') })}
          >
            {formatRankingCount(String(day.local_tokens), locale)}
          </span>
          <span role="cell" className="ranking-day-num">
            {day.committed_revision > 0 ? (
              <span title={t('ranking.drawer.revision_tag', { rev: String(day.committed_revision) })}>
                {formatRankingCount(String(day.committed_tokens), locale)}
              </span>
            ) : (
              <span className="ranking-day-none">—</span>
            )}
          </span>
          <span role="cell" className="ranking-day-state">
            <Badge tone={rankingDayTone(day.status)} size="sm">
              {t(dayStatusKey)}
            </Badge>
          </span>
        </div>
        {day.has_ingest_gap ? (
          <div className="ranking-day-note">
            <Notice tone="info" title={t('ranking.drawer.ingest_gap_note')} />
          </div>
        ) : null}
        {day.status === 'conflict' || day.status === 'regression_hold' ? (
          <div className="ranking-day-note">
            <Notice
              tone="warn"
              title={
                day.status === 'conflict'
                  ? t('ranking.drawer.conflict_note', { remote: String(day.remote_conflict_revision ?? day.committed_revision) })
                  : t('ranking.drawer.regression_note')
              }
              action={canSync ? (
                <Button
                  size="sm"
                  icon={<RefreshCw size={13} aria-hidden="true" />}
                  loading={syncing}
                  onClick={() => handleForceOverwrite(day.utc_day)}
                >
                  {t('ranking.action.force_sync')}
                </Button>
              ) : undefined}
            />
          </div>
        ) : day.last_error_message ? (
          <div className="ranking-day-note">
            <Notice tone="error" title={day.last_error_message} />
          </div>
        ) : null}
      </Fragment>
    );
  };

  return (
    <>
      <Dialog
        className="config-dialog ranking-drawer"
        backdropClassName="ranking-drawer-backdrop"
        scrollable
        title={t('ranking.drawer.title')}
        onClose={onClose}
        dismissOnBackdrop
        data-testid="ranking-manage-drawer"
      >
        <div className="ranking-drawer-content">
          <section className="ranking-drawer-section">
            <div className="ranking-seat-head">
              <RankingAvatar avatarUrl={status.avatar_url} avatarId={status.avatar_id} name={status.display_name} size={40} />
              <div className="ranking-seat-head-text">
                {status.display_name ? <span className="ranking-seat-head-name">{status.display_name}</span> : null}
                <div className="ranking-meta-line">
                  <Badge tone={rankingParticipationTone(status.participation_state, status.reporting_enabled)} size="sm">
                    {t(`ranking.status.${status.participation_state}` as MessageKey)}
                  </Badge>
                  {status.last_sync_at_ms ? (
                    <span>{t('ranking.strip.last_sync', { time: formatLocalMonthDayTime(status.last_sync_at_ms) })}</span>
                  ) : null}
                </div>
              </div>
              {canSyncProfile ? (
                <IconButton
                  variant="ghost"
                  size="sm"
                  aria-label={t('ranking.action.sync_profile')}
                  title={t('ranking.action.sync_profile')}
                  onClick={onOpenSyncModal}
                  data-testid="ranking-sync-profile"
                >
                  <GithubMark size={16} />
                </IconButton>
              ) : null}
            </div>

            <dl className="ranking-fact-list">
              {status.client_id ? (
                <div className="ranking-fact-row">
                  <dt>{t('ranking.drawer.seat_id')}</dt>
                  <dd>
                    <code>{status.client_id}</code>
                    <IconButton
                      variant="ghost"
                      size="xs"
                      aria-label={t('ranking.drawer.seat_id')}
                      onClick={() => copyText(status.client_id ?? '')}
                    >
                      <Copy size={13} aria-hidden="true" />
                    </IconButton>
                  </dd>
                </div>
              ) : null}
              {fullServerId ? (
                <div className="ranking-fact-row">
                  <dt>{t('ranking.drawer.cpa_server_id')}</dt>
                  <dd>
                    <code title={fullServerId}>{formatCompactServerId(fullServerId)}</code>
                    <IconButton
                      variant="ghost"
                      size="xs"
                      aria-label={t('ranking.drawer.cpa_server_id')}
                      onClick={() => copyText(fullServerId)}
                    >
                      <Copy size={13} aria-hidden="true" />
                    </IconButton>
                  </dd>
                </div>
              ) : null}
              <div className="ranking-fact-row">
                <dt>{t('ranking.drawer.service_url')}</dt>
                <dd>
                  <span className="ranking-fact-url" title={status.service_url}>{status.service_url}</span>
                  <IconButton
                    variant="ghost"
                    size="xs"
                    aria-label={t('ranking.action.open_external')}
                    title={t('ranking.action.open_external')}
                    onClick={() => void openExternalUrl({ url: status.service_url })}
                  >
                    <ExternalLink size={13} aria-hidden="true" />
                  </IconButton>
                </dd>
              </div>
            </dl>
          </section>

          <section className="ranking-drawer-section">
            <div className="ranking-section-head">
              <h4>{t('ranking.drawer.reporting_section')}</h4>
              <div className="ranking-drawer-tools">
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<Eye size={14} aria-hidden="true" />}
                  onClick={() => setIsPreviewOpen(true)}
                  data-testid="ranking-open-preview-btn"
                >
                  {t('ranking.action.open_preview')}
                </Button>
                {canSync ? (
                  <Button
                    size="sm"
                    icon={<Upload size={14} aria-hidden="true" />}
                    loading={syncing}
                    onClick={() => void handleSync({})}
                    data-testid="ranking-drawer-sync-now"
                  >
                    {t('ranking.action.report_now')}
                  </Button>
                ) : null}
              </div>
            </div>

            {canToggleReporting ? (
              <div
                className="ranking-schedule-card"
                data-active={status.reporting_enabled ? 'true' : undefined}
                data-testid="ranking-schedule-card"
              >
                <div className="ranking-schedule-card-main">
                  <span className="ranking-schedule-card-icon" aria-hidden="true">
                    <Clock size={16} />
                  </span>
                  <div className="ranking-schedule-card-copy">
                    <div className="ranking-schedule-card-head">
                      <label htmlFor={scheduleSwitchId} className="ranking-schedule-card-title">
                        {t('ranking.drawer.reporting_switch')}
                      </label>
                      <Badge
                        tone={status.reporting_enabled ? 'success' : 'neutral'}
                        size="sm"
                        data-testid="ranking-schedule-card-badge"
                      >
                        {status.reporting_enabled
                          ? t('ranking.schedule.interval_badge', { interval: savedIntervalText })
                          : t('ranking.schedule.off_badge')}
                      </Badge>
                    </div>
                    <p id={scheduleDescId} className="ranking-schedule-card-desc">
                      {t(
                        status.reporting_enabled ? 'ranking.schedule.desc_on' : 'ranking.schedule.desc_off',
                        { interval: savedIntervalText },
                      )}
                    </p>
                  </div>
                  <Switch
                    id={scheduleSwitchId}
                    checked={status.reporting_enabled}
                    disabled={togglingReporting || (!status.usage_ingest_active && !status.reporting_enabled)}
                    onChange={(event) => void onToggleReporting(event.currentTarget.checked)}
                    aria-label={t('ranking.drawer.reporting_switch')}
                    aria-describedby={scheduleDescId}
                    data-testid="ranking-reporting-switch"
                  />
                </div>

                <RankingIntervalEditor
                  savedSeconds={savedIntervalSeconds}
                  disabled={togglingReporting}
                  onApply={onUpdateSyncInterval}
                />
              </div>
            ) : null}

            <div role="table" className="ranking-days" aria-label={t('ranking.drawer.reporting_section')}>
              <div role="row" className="ranking-day-row ranking-day-head">
                <span role="columnheader" />
                <span role="columnheader" className="ranking-day-num">{t('ranking.drawer.local_stats')}</span>
                <span role="columnheader" className="ranking-day-num">{t('ranking.drawer.committed_stats')}</span>
                <span role="columnheader" />
              </div>
              {renderDay(t('ranking.drawer.today_label'), status.today)}
              {renderDay(t('ranking.drawer.yesterday_label'), status.yesterday)}
            </div>
            <p className="ranking-days-footnote">{t('ranking.drawer.scope_note')}</p>
          </section>

          {canResetBinding ? (
            <section className="ranking-drawer-section">
              <div className="ranking-section-head">
                <h4>{t('ranking.drawer.danger_section')}</h4>
              </div>
              <div className="ranking-danger-actions">
                {canWithdraw ? (
                  <Button
                    variant="danger"
                    icon={<Ban size={14} aria-hidden="true" />}
                    loading={withdrawing}
                    onClick={handleWithdraw}
                    data-testid="ranking-withdraw-btn"
                  >
                    {t('ranking.action.withdraw')}
                  </Button>
                ) : null}
                <Button
                  variant="ghost"
                  icon={<RotateCcw size={14} aria-hidden="true" />}
                  disabled={status.reporting_enabled && status.participation_state === 'active'}
                  loading={resetting}
                  onClick={handleReset}
                  data-testid="ranking-reset-btn"
                >
                  {t('ranking.action.reset')}
                </Button>
              </div>
            </section>
          ) : null}
        </div>
      </Dialog>

      <RankingPreviewModal open={open && isPreviewOpen} onClose={() => setIsPreviewOpen(false)} />
    </>
  );
}
