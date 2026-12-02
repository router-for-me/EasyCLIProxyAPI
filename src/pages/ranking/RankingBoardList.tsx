import { useMemo } from 'react';
import { Badge } from '../../components/Badge';
import { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import {
  BOARD_METRIC_KIND,
  formatRankingCount,
  formatRankingDuration,
  formatRankingExactCount,
  formatRankingExactMetric,
  formatRankingMetric,
  formatRankingPercent,
  type RankingBoard,
  type RankingLeaderboardEntry,
} from '../../types/ranking';
import { RankingAvatar } from './RankingAvatar';
import { RankingClientList } from './RankingClients';

export const BOARD_LABEL_KEYS: Record<RankingBoard, MessageKey> = {
  overall: 'ranking.boards.overall',
  usage: 'ranking.boards.usage',
  cache: 'ranking.boards.cache',
  success: 'ranking.boards.success',
  ttft: 'ranking.boards.ttft',
};

export const BOARD_FORMULA_KEYS: Record<RankingBoard, MessageKey> = {
  overall: 'ranking.boards.formula_overall',
  usage: 'ranking.boards.formula_usage',
  cache: 'ranking.boards.formula_cache',
  success: 'ranking.boards.formula_success',
  ttft: 'ranking.boards.formula_ttft',
};

export const BOARD_METRIC_KEYS: Record<RankingBoard, MessageKey> = {
  overall: 'ranking.boards.overall_metric',
  usage: 'ranking.boards.usage_metric',
  cache: 'ranking.boards.cache_metric',
  success: 'ranking.boards.success_metric',
  ttft: 'ranking.boards.ttft_metric',
};

interface RowContext {
  board: RankingBoard;
  myClientId?: string;
}

function podiumOf(entry: RankingLeaderboardEntry): number | undefined {
  return entry.rank <= 3 ? entry.rank : undefined;
}

/** Splits a formatted metric like "94.29 pts", "1.97 B", or "99.80%" into value + muted unit. */
function splitMetricUnit(formatted: string): { value: string; unit: string } {
  if (!formatted || formatted === '—') return { value: formatted || '—', unit: '' };
  if (formatted.endsWith('%')) {
    return { value: formatted.slice(0, -1), unit: '%' };
  }
  const spaceIdx = formatted.indexOf(' ');
  if (spaceIdx > 0) {
    return {
      value: formatted.slice(0, spaceIdx),
      unit: formatted.slice(spaceIdx + 1),
    };
  }
  return { value: formatted, unit: '' };
}

function MetricReading({
  formatted,
  title,
  primary = false,
}: {
  formatted: string;
  title?: string;
  primary?: boolean;
}) {
  const { value, unit } = splitMetricUnit(formatted);
  return (
    <span className={primary ? 'ranking-reading is-primary' : 'ranking-reading'} title={title}>
      <span className="ranking-reading-val">{value}</span>
      {unit ? <span className="ranking-reading-unit">{unit}</span> : null}
    </span>
  );
}

function RankingRowCells({ entry, context }: { entry: RankingLeaderboardEntry; context: RowContext }) {
  const { t, locale } = useI18n();
  const { board, myClientId } = context;
  const kind = BOARD_METRIC_KIND[board];
  const pointsUnit = t('ranking.boards.points_unit');
  const formatted = formatRankingMetric(entry.metric, kind, { locale, pointsUnit });
  const exact = formatRankingExactMetric(entry.metric, kind, pointsUnit);
  const isSelf = Boolean(myClientId && entry.client_id === myClientId);
  const details = board === 'overall' ? entry.details : null;

  const renderCount = (raw: string | undefined) => {
    const shown = formatRankingCount(raw, locale);
    const full = formatRankingExactCount(raw);
    return <MetricReading formatted={shown} title={full !== shown ? full : undefined} />;
  };

  return (
    <>
      <span role="cell" className="ranking-cell-rank">
        <span className="ranking-rank-badge" data-place={entry.rank <= 3 ? entry.rank : undefined}>
          {entry.rank}
        </span>
      </span>
      <span role="cell" className="ranking-cell-who">
        <RankingAvatar avatarUrl={entry.avatar_url} avatarId={entry.avatar_id} name={entry.display_name} size={34} />
        <span className="ranking-who-text">
          <span className="ranking-who-line">
            <span className="ranking-who-name" title={entry.display_name}>{entry.display_name}</span>
            <RankingClientList slugs={entry.reporting_clients} className="ranking-who-clients" />
            {isSelf ? <Badge tone="info" size="sm">{t('ranking.table.you_tag')}</Badge> : null}
          </span>
          {details ? (
            <span className="ranking-who-sub">
              <span>{formatRankingCount(details.total_tokens, locale)}</span>
              <span>·</span>
              <span>{formatRankingPercent(details.success_rate)}</span>
            </span>
          ) : null}
        </span>
      </span>
      <span role="cell" className="ranking-cell-metric">
        <MetricReading
          formatted={formatted}
          title={exact !== formatted ? exact : undefined}
          primary
        />
      </span>
      {board === 'overall' ? (
        <>
          <span role="cell" className="ranking-cell-num" data-col="tokens">{renderCount(details?.total_tokens)}</span>
          <span role="cell" className="ranking-cell-num" data-col="requests">{renderCount(details?.request_count)}</span>
          <span role="cell" className="ranking-cell-num" data-col="success">
            <MetricReading formatted={formatRankingPercent(details?.success_rate)} />
          </span>
          <span role="cell" className="ranking-cell-num" data-col="cache">
            <MetricReading formatted={formatRankingPercent(details?.cache_read_rate)} />
          </span>
          <span role="cell" className="ranking-cell-num" data-col="ttft">
            <MetricReading formatted={formatRankingDuration(details?.ttft_mean_ms)} />
          </span>
          <span role="cell" className="ranking-cell-num" data-col="latency">
            <MetricReading formatted={formatRankingDuration(details?.latency_mean_ms)} />
          </span>
        </>
      ) : null}
    </>
  );
}

export interface RankingBoardListProps {
  board: RankingBoard;
  entries: readonly RankingLeaderboardEntry[];
  isSelfListed: boolean;
  myClientId?: string;
  myEntry: RankingLeaderboardEntry | null;
  emptyText: string;
}

export function RankingBoardList({
  board,
  entries,
  isSelfListed,
  myClientId,
  myEntry,
  emptyText,
}: RankingBoardListProps) {
  const { t } = useI18n();
  const context = useMemo<RowContext>(() => ({ board, myClientId }), [board, myClientId]);
  const metricLabel = t(BOARD_METRIC_KEYS[board]);

  return (
    <div className="ranking-board" data-board={board === 'overall' ? 'overall' : 'single'}>
      <div role="table" aria-label={t('ranking.title')}>
        <div role="row" className="ranking-row ranking-row-head">
          <span role="columnheader" className="ranking-cell-rank">{t('ranking.table.rank')}</span>
          <span role="columnheader">{t('ranking.table.participant')}</span>
          <span role="columnheader" className="ranking-cell-metric">{metricLabel}</span>
          {board === 'overall' ? (
            <>
              <span role="columnheader" className="ranking-cell-num" data-col="tokens">{t('ranking.table.tokens')}</span>
              <span role="columnheader" className="ranking-cell-num" data-col="requests">{t('ranking.table.requests')}</span>
              <span role="columnheader" className="ranking-cell-num" data-col="success">{t('ranking.table.success_rate')}</span>
              <span role="columnheader" className="ranking-cell-num" data-col="cache">{t('ranking.table.cache_rate')}</span>
              <span role="columnheader" className="ranking-cell-num" data-col="ttft">{t('ranking.table.ttft')}</span>
              <span role="columnheader" className="ranking-cell-num" data-col="latency">{t('ranking.table.latency')}</span>
            </>
          ) : null}
        </div>

        {entries.length === 0 ? (
          <div className="ranking-board-empty">{emptyText}</div>
        ) : (
          <div role="rowgroup" className="ranking-rows">
            {entries.map((entry) => (
              <div
                key={entry.client_id}
                role="row"
                className="ranking-row"
                data-ranking-client={entry.client_id}
                data-podium={podiumOf(entry)}
                data-self={myClientId && entry.client_id === myClientId ? 'true' : undefined}
              >
                <RankingRowCells entry={entry} context={context} />
              </div>
            ))}
          </div>
        )}

        {myEntry && !isSelfListed ? (
          <div role="rowgroup" className="ranking-rows-detached">
            <div role="row" className="ranking-row" data-self="true" data-podium={podiumOf(myEntry)}>
              <RankingRowCells entry={myEntry} context={context} />
            </div>
          </div>
        ) : null}
      </div>
    </div>
  );
}
