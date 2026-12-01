import { Crown } from 'lucide-react';
import { Badge } from '../../components/Badge';
import { useI18n } from '../../i18n';
import {
  BOARD_METRIC_KIND,
  computeRankingMetricRatio,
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
import { BOARD_METRIC_KEYS } from './RankingBoardList';
import { RankingClientList } from './RankingClients';

const PLACES = [1, 2, 3] as const;

export function RankingPlaceBadge({ place }: { place: number }) {
  const { t } = useI18n();
  const label = t('ranking.table.rank_label', { rank: String(place) });
  return (
    <span className="ranking-stand-medal" role="img" aria-label={label}>
      {place === 1 ? <Crown size={12} strokeWidth={2.4} aria-hidden="true" /> : place}
    </span>
  );
}

export function RankingPodium({
  board,
  entries,
  myClientId,
}: {
  board: RankingBoard;
  entries: readonly RankingLeaderboardEntry[];
  myClientId?: string;
}) {
  const { t, locale } = useI18n();
  if (entries.length === 0) return null;
  const kind = BOARD_METRIC_KIND[board];
  const pointsUnit = t('ranking.boards.points_unit');
  const metricLabel = t(BOARD_METRIC_KEYS[board]);
  const leaderMetric = entries[0]?.metric;

  return (
    <ol className="ranking-podium" aria-label={t('ranking.table.podium_label')} data-testid="ranking-podium">
      {PLACES.map((place) => {
        const entry = entries[place - 1];
        if (!entry) return <li key={place} className="ranking-stand-vacant" data-place={place} aria-hidden="true" />;
        const isSelf = Boolean(myClientId && entry.client_id === myClientId);
        const formatted = formatRankingMetric(entry.metric, kind, { locale, pointsUnit });
        const exact = formatRankingExactMetric(entry.metric, kind, pointsUnit);
        const ratio = computeRankingMetricRatio(entry.metric, board, leaderMetric);
        const details = entry.details;
        const tokens = formatRankingCount(details?.total_tokens, locale);
        const exactTokens = formatRankingExactCount(details?.total_tokens);
        return (
          <li key={place} className="ranking-stand" data-place={place} data-ranking-stand={entry.client_id}>
            <span className="ranking-stand-place" aria-hidden="true">{place}</span>
            <div className="ranking-stand-head">
              <span className="ranking-stand-avatar">
                <RankingAvatar
                  avatarUrl={entry.avatar_url}
                  avatarId={entry.avatar_id}
                  name={entry.display_name}
                  size={place === 1 ? 50 : 44}
                />
                <RankingPlaceBadge place={place} />
              </span>
              <div className="ranking-stand-who">
                <div className="ranking-stand-name-row">
                  <span className="ranking-stand-name" title={entry.display_name}>
                    {entry.display_name}
                  </span>
                  <RankingClientList slugs={entry.reporting_clients} />
                </div>
                <div className="ranking-stand-sub-row">
                  {isSelf ? (
                    <Badge tone="info" size="sm">{t('ranking.table.you_tag')}</Badge>
                  ) : null}
                  <span className="ranking-stand-label">{metricLabel}</span>
                </div>
              </div>
            </div>
            <div className="ranking-stand-reading">
              <span className="ranking-stand-value" title={exact !== formatted ? exact : undefined}>{formatted}</span>
              <span className="ranking-stand-bar" aria-hidden="true">
                <span style={{ transform: `scaleX(${ratio})` }} />
              </span>
            </div>
            {details ? (
              <dl className="ranking-stand-facts">
                <div>
                  <dt>{t('ranking.table.tokens')}</dt>
                  <dd title={exactTokens !== tokens ? exactTokens : undefined}>{tokens}</dd>
                </div>
                <div>
                  <dt>{t('ranking.table.success_rate')}</dt>
                  <dd>{formatRankingPercent(details.success_rate)}</dd>
                </div>
                <div>
                  <dt>{t('ranking.table.ttft')}</dt>
                  <dd>{formatRankingDuration(details.ttft_mean_ms)}</dd>
                </div>
              </dl>
            ) : null}
          </li>
        );
      })}
    </ol>
  );
}
