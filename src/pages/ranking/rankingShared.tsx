import type { ReactNode } from 'react';
import { publishGlobalNotice } from '../../appNotice';
import { Badge } from '../../components/Badge';
import { Button } from '../../components/Button';
import { Notice } from '../../components/Notice';
import type { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import { formatCachedNumber } from '../../services/intlCache';
import { syncRankingNow } from '../../services/ranking';
import { describeRankingSyncInterval, parseRankingRpcError, type RankingStatus } from '../../types/ranking';

type Translate = ReturnType<typeof useI18n>['t'];

export const formatEnCount = (value: number): string => formatCachedNumber('en-US', value);

export const formatIntervalText = (t: Translate, seconds?: number | null): string => {
  const desc = describeRankingSyncInterval(seconds);
  return t(desc.key as MessageKey, desc.params);
};

export const canToggleRankingReporting = (s: RankingStatus | null | undefined): boolean =>
  Boolean(s && (s.participation_state === 'active' || s.participation_state === 'paused'));

export const canSyncRanking = (s: RankingStatus | null | undefined, requireIngest = false): boolean =>
  Boolean(s && s.has_credential && s.client_id && (!requireIngest || s.usage_ingest_active)
    && (s.participation_state === 'active' || s.participation_state === 'paused' || s.participation_state === 'disabled'));

export async function runRankingSync(
  t: Translate,
  payload: { forceConflictOverride?: boolean; targetDay?: string } | undefined,
  onStatusUpdated: (next: RankingStatus) => void,
  onLeaderboardDirty: () => void,
): Promise<void> {
  try {
    const res = await syncRankingNow(payload ?? {});
    onStatusUpdated(res.status);
    onLeaderboardDirty();
    if (res.failed_days.length > 0) publishGlobalNotice(res.status.last_error_message || t('ranking.day_status.error'), 'error');
    else publishGlobalNotice(t(res.synced_days.length > 0 ? 'ranking.toast.synced' : 'ranking.toast.synced_noop'), res.synced_days.length > 0 ? 'success' : 'info');
  } catch (err) {
    publishGlobalNotice(parseRankingRpcError(err).message, 'error');
  }
}

export function RankingErrorNotice({
  tone = 'error', title, actionLabel, detail, onRetry,
}: { tone?: 'info' | 'warn' | 'error'; title: string; actionLabel: string; detail?: string; onRetry: () => void }) {
  return (
    <Notice tone={tone} title={title} action={<Button size="sm" onClick={onRetry}>{actionLabel}</Button>}>
      {detail}
    </Notice>
  );
}

export function RankingTipCard({
  heading, rows, note,
}: { heading: string; rows: readonly { label: string; value: string }[]; note: string }) {
  return (
    <div className="ranking-tip-card">
      <div className="ranking-tip-heading">{heading}</div>
      {rows.map(row => (
        <div className="ranking-tip-row" key={row.label}><span>{row.label}</span><span>{row.value}</span></div>
      ))}
      <div className="ranking-tip-note">{note}</div>
    </div>
  );
}

export function RankingScheduleCopy({
  enabled, intervalText, t, prefix, titleNode, badgeTestId, descId,
}: {
  enabled: boolean; intervalText: string; t: Translate; prefix: 'card' | 'popover';
  titleNode: ReactNode; badgeTestId: string; descId?: string;
}) {
  return (
    <div className={`ranking-schedule-${prefix}-copy`}>
      <div className={prefix === 'card' ? 'ranking-schedule-card-head' : 'ranking-schedule-popover-title-line'}>
        {titleNode}
        <Badge tone={enabled ? 'success' : 'neutral'} size="sm" data-testid={badgeTestId}>
          {enabled ? t('ranking.schedule.interval_badge', { interval: intervalText }) : t('ranking.schedule.off_badge')}
        </Badge>
      </div>
      <p id={descId} className={`ranking-schedule-${prefix}-desc`}>
        {t(enabled ? 'ranking.schedule.desc_on' : 'ranking.schedule.desc_off', { interval: intervalText })}
      </p>
    </div>
  );
}
