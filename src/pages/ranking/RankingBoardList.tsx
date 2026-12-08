import { useMemo } from 'react';
import { Badge } from '../../components/Badge';
import { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import {
  BOARD_METRIC_KIND, formatRankingCount, formatRankingDuration, formatRankingExactCount,
  formatRankingExactMetric, formatRankingMetric, formatRankingPercent,
  type RankingBoard, type RankingLeaderboardEntry,
} from '../../types/ranking';
import { RankingAvatar } from './RankingAvatar';
import { RankingClientList } from './RankingClients';

export const BOARD_LABEL_KEYS: Record<RankingBoard, MessageKey> = {
  usage: 'ranking.boards.usage', cost: 'ranking.boards.cost', overall: 'ranking.boards.overall',
  cache: 'ranking.boards.cache', success: 'ranking.boards.success', ttft: 'ranking.boards.ttft',
};
export const BOARD_FORMULA_KEYS: Record<RankingBoard, MessageKey> = {
  usage: 'ranking.boards.formula_usage', cost: 'ranking.boards.formula_cost', overall: 'ranking.boards.formula_overall',
  cache: 'ranking.boards.formula_cache', success: 'ranking.boards.formula_success', ttft: 'ranking.boards.formula_ttft',
};
export const BOARD_METRIC_KEYS: Record<RankingBoard, MessageKey> = {
  usage: 'ranking.boards.usage_metric', cost: 'ranking.boards.cost_metric', overall: 'ranking.boards.overall_metric',
  cache: 'ranking.boards.cache_metric', success: 'ranking.boards.success_metric', ttft: 'ranking.boards.ttft_metric',
};

type OverallDetails = NonNullable<RankingLeaderboardEntry['details']>;
const OVERALL_COLS: readonly {
  col: string; label: MessageKey; format: (d: OverallDetails | null | undefined, locale: string) => { shown: string; title?: string };
}[] = [
  { col: 'tokens', label: 'ranking.table.tokens', format: (d, loc) => { const s = formatRankingCount(d?.total_tokens, loc), f = formatRankingExactCount(d?.total_tokens); return { shown: s, title: f !== s ? f : undefined }; } },
  { col: 'requests', label: 'ranking.table.requests', format: (d, loc) => { const s = formatRankingCount(d?.request_count, loc), f = formatRankingExactCount(d?.request_count); return { shown: s, title: f !== s ? f : undefined }; } },
  { col: 'success', label: 'ranking.table.success_rate', format: d => ({ shown: formatRankingPercent(d?.success_rate) }) },
  { col: 'cache', label: 'ranking.table.cache_rate', format: d => ({ shown: formatRankingPercent(d?.cache_read_rate) }) },
  { col: 'ttft', label: 'ranking.table.ttft', format: d => ({ shown: formatRankingDuration(d?.ttft_mean_ms) }) },
  { col: 'latency', label: 'ranking.table.latency', format: d => ({ shown: formatRankingDuration(d?.latency_mean_ms) }) },
];

const podiumOf = (e: RankingLeaderboardEntry) => (e.rank <= 3 ? e.rank : undefined);

function MetricReading({ formatted, title, primary = false }: { formatted: string; title?: string; primary?: boolean }) {
  let value = formatted || '—', unit = '';
  if (formatted && formatted !== '—') {
    if (formatted.endsWith('%')) { value = formatted.slice(0, -1); unit = '%'; }
    else { const i = formatted.indexOf(' '); if (i > 0) { value = formatted.slice(0, i); unit = formatted.slice(i + 1); } }
  }
  return (
    <span className={primary ? 'ranking-reading is-primary' : 'ranking-reading'} title={title}>
      <span className="ranking-reading-val">{value}</span>
      {unit ? <span className="ranking-reading-unit">{unit}</span> : null}
    </span>
  );
}

function RankingRowCells({ entry, context }: { entry: RankingLeaderboardEntry; context: { board: RankingBoard; myClientId?: string } }) {
  const { t, locale } = useI18n();
  const { board, myClientId } = context;
  const kind = BOARD_METRIC_KIND[board];
  const pointsUnit = t('ranking.boards.points_unit');
  const formatted = formatRankingMetric(entry.metric, kind, { locale, pointsUnit });
  const exact = formatRankingExactMetric(entry.metric, kind, pointsUnit);
  const details = board === 'overall' ? entry.details : null;

  return <>
    <span role="cell" className="ranking-cell-rank"><span className="ranking-rank-badge" data-place={podiumOf(entry)}>{entry.rank}</span></span>
    <span role="cell" className="ranking-cell-who">
      <RankingAvatar avatarUrl={entry.avatar_url} avatarId={entry.avatar_id} name={entry.display_name} size={34} />
      <span className="ranking-who-text">
        <span className="ranking-who-line">
          <span className="ranking-who-name" title={entry.display_name}>{entry.display_name}</span>
          <RankingClientList slugs={entry.reporting_clients} className="ranking-who-clients" />
          {myClientId && entry.client_id === myClientId ? <Badge tone="info" size="sm">{t('ranking.table.you_tag')}</Badge> : null}
        </span>
        {details ? <span className="ranking-who-sub"><span>{formatRankingCount(details.total_tokens, locale)}</span><span>·</span><span>{formatRankingPercent(details.success_rate)}</span></span> : null}
      </span>
    </span>
    <span role="cell" className="ranking-cell-metric"><MetricReading formatted={formatted} title={exact !== formatted ? exact : undefined} primary /></span>
    {board === 'overall' ? OVERALL_COLS.map(c => {
      const { shown, title } = c.format(details, locale);
      return <span key={c.col} role="cell" className="ranking-cell-num" data-col={c.col}><MetricReading formatted={shown} title={title} /></span>;
    }) : null}
  </>;
}

export interface RankingBoardListProps {
  board: RankingBoard; entries: readonly RankingLeaderboardEntry[]; isSelfListed: boolean;
  myClientId?: string; myEntry: RankingLeaderboardEntry | null; emptyText: string;
}

export function RankingBoardList({ board, entries, isSelfListed, myClientId, myEntry, emptyText }: RankingBoardListProps) {
  const { t } = useI18n();
  const context = useMemo(() => ({ board, myClientId }), [board, myClientId]);

  return (
    <div className="ranking-board" data-board={board === 'overall' ? 'overall' : 'single'}>
      <div role="table" aria-label={t('ranking.title')}>
        <div role="row" className="ranking-row ranking-row-head">
          <span role="columnheader" className="ranking-cell-rank">{t('ranking.table.rank')}</span>
          <span role="columnheader">{t('ranking.table.participant')}</span>
          <span role="columnheader" className="ranking-cell-metric">{t(BOARD_METRIC_KEYS[board])}</span>
          {board === 'overall' ? OVERALL_COLS.map(c => (
            <span key={c.col} role="columnheader" className="ranking-cell-num" data-col={c.col}>{t(c.label)}</span>
          )) : null}
        </div>
        {entries.length === 0 ? <div className="ranking-board-empty">{emptyText}</div> : (
          <div role="rowgroup" className="ranking-rows">
            {entries.map(entry => (
              <div key={entry.client_id} role="row" className="ranking-row" data-ranking-client={entry.client_id}
                data-podium={podiumOf(entry)} data-self={myClientId && entry.client_id === myClientId ? 'true' : undefined}>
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
