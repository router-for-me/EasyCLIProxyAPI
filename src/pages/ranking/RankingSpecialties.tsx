import { useEffect, useState } from 'react';
import { ChevronRight, Crown, Layers, ShieldCheck, Zap } from 'lucide-react';
import { Badge } from '../../components/Badge';
import { Button } from '../../components/Button';
import { Dialog } from '../../components/Dialog';
import { Notice } from '../../components/Notice';
import { useI18n } from '../../i18n';
import { getRankingLeaderboard } from '../../services/ranking';
import {
  BOARD_METRIC_KIND,
  formatRankingMetric,
  parseRankingRpcError,
  type RankingBoard,
  type RankingLeaderboardResponse,
  type RankingPeriod,
} from '../../types/ranking';
import { RankingAvatar } from './RankingAvatar';
import { BOARD_FORMULA_KEYS, BOARD_LABEL_KEYS, RankingBoardList } from './RankingBoardList';

export const SPECIALTY_BOARDS = ['cache', 'success', 'ttft'] as const satisfies readonly RankingBoard[];
export type RankingSpecialty = (typeof SPECIALTY_BOARDS)[number];

export function isRankingSpecialty(board: RankingBoard): board is RankingSpecialty {
  return (SPECIALTY_BOARDS as readonly RankingBoard[]).includes(board);
}

function SpecialtyIcon({ board }: { board: RankingSpecialty }) {
  switch (board) {
    case 'cache':
      return <Layers size={14} aria-hidden="true" />;
    case 'success':
      return <ShieldCheck size={14} aria-hidden="true" />;
    case 'ttft':
      return <Zap size={14} aria-hidden="true" />;
  }
}

function rankOf(board: RankingLeaderboardResponse | undefined, myClientId: string | undefined): number | null {
  if (!board || !myClientId) return null;
  const listed = board.entries.find((entry) => entry.client_id === myClientId);
  return listed?.rank ?? board.my_entry?.rank ?? null;
}

interface RankingSpecialtiesProps {
  period: RankingPeriod;
  refreshSeq: number;
  myClientId?: string;
  onOpen: (board: RankingSpecialty) => void;
}

type SpecialtyState = {
  data?: RankingLeaderboardResponse;
  loading: boolean;
  error?: string;
};

export function RankingSpecialties({ period, refreshSeq, myClientId, onOpen }: RankingSpecialtiesProps) {
  const { t, locale } = useI18n();
  const [boards, setBoards] = useState<Record<RankingSpecialty, SpecialtyState>>({
    cache: { loading: true },
    success: { loading: true },
    ttft: { loading: true },
  });

  useEffect(() => {
    let cancelled = false;
    setBoards((prev) => ({
      cache: { ...prev.cache, loading: true, error: undefined },
      success: { ...prev.success, loading: true, error: undefined },
      ttft: { ...prev.ttft, loading: true, error: undefined },
    }));

    for (const board of SPECIALTY_BOARDS) {
      void getRankingLeaderboard(board, period, refreshSeq > 0)
        .then((data) => {
          if (cancelled) return;
          setBoards((prev) => ({
            ...prev,
            [board]: { data, loading: false },
          }));
        })
        .catch((err) => {
          if (cancelled) return;
          setBoards((prev) => ({
            ...prev,
            [board]: { ...prev[board], loading: false, error: parseRankingRpcError(err).message },
          }));
        });
    }

    return () => {
      cancelled = true;
    };
  }, [period, refreshSeq]);

  const pointsUnit = t('ranking.boards.points_unit');

  return (
    <section className="ranking-specialties" aria-labelledby="ranking-specialties-heading" data-testid="ranking-specialties">
      <h3 id="ranking-specialties-heading" className="ranking-specialties-heading">
        {t('ranking.specialty.heading')}
      </h3>
      <ul className="ranking-specialty-list">
        {SPECIALTY_BOARDS.map((board) => {
          const state = boards[board];
          const data = state.data;
          const leader = data?.entries[0];
          const myRank = rankOf(data, myClientId);
          return (
            <li key={board} className="ranking-specialty-item">
              <button
                type="button"
                className="ranking-specialty-card"
                onClick={() => onOpen(board)}
                aria-haspopup="dialog"
                data-testid={`ranking-specialty-${board}`}
              >
                <span className="ranking-specialty-head">
                  <span className="ranking-specialty-icon" data-board={board}>
                    <SpecialtyIcon board={board} />
                  </span>
                  <span className="ranking-specialty-label">{t(BOARD_LABEL_KEYS[board])}</span>
                  {myRank !== null ? (
                    <span className="ranking-specialty-mine">
                      <Badge tone="info" size="sm">{t('ranking.table.you_tag')}</Badge>
                      <span>{t('ranking.specialty.rank', { rank: String(myRank) })}</span>
                    </span>
                  ) : null}
                  <ChevronRight size={14} className="ranking-specialty-cue" aria-hidden="true" />
                </span>
                <span className="ranking-specialty-leader">
                  {leader ? (
                    <>
                      <span className="ranking-specialty-avatar">
                        <RankingAvatar avatarUrl={leader.avatar_url} avatarId={leader.avatar_id} name={leader.display_name} size={30} />
                      </span>
                      <span className="ranking-specialty-who">
                        <Crown size={13} className="ranking-specialty-crown" aria-hidden="true" />
                        <span className="ranking-specialty-name" title={leader.display_name}>{leader.display_name}</span>
                      </span>
                      <span className="ranking-specialty-value">
                        {formatRankingMetric(leader.metric, BOARD_METRIC_KIND[board], { locale, pointsUnit })}
                      </span>
                    </>
                  ) : data ? (
                    <span className="ranking-specialty-empty">{t('ranking.specialty.empty')}</span>
                  ) : state.error ? (
                    <span className="ranking-specialty-empty">{t('ranking.table.load_error_title')}</span>
                  ) : (
                    <span className="ranking-specialty-skeleton" aria-hidden="true" />
                  )}
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

interface RankingSpecialtyModalProps {
  board: RankingSpecialty | null;
  period: RankingPeriod;
  periodLabel: string;
  myClientId?: string;
  onClose: () => void;
}

export function RankingSpecialtyModal({
  board,
  period,
  periodLabel,
  myClientId,
  onClose,
}: RankingSpecialtyModalProps) {
  const { t } = useI18n();
  const [data, setData] = useState<RankingLeaderboardResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [retryTick, setRetryTick] = useState(0);

  useEffect(() => {
    if (!board) return undefined;
    let cancelled = false;
    setLoading(true);
    setError(null);

    void getRankingLeaderboard(board, period, retryTick > 0)
      .then((res) => {
        if (cancelled) return;
        setData(res);
      })
      .catch((err) => {
        if (cancelled) return;
        setError(parseRankingRpcError(err).message);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [board, period, retryTick]);

  if (!board) return null;

  const entries = data?.entries ?? [];

  return (
    <Dialog
      size="lg"
      scrollable
      title={t(BOARD_LABEL_KEYS[board])}
      subtitle={t(BOARD_FORMULA_KEYS[board])}
      onClose={onClose}
      dismissOnBackdrop
      data-testid="ranking-specialty-modal"
    >
      <div className="ranking-specialty-modal-body">
        {data ? (
          <div className="ranking-meta-line">
            <span>{periodLabel}</span>
            <span>·</span>
            <span>
              {data.total_entries === 1
                ? t('ranking.table.participants_one')
                : t('ranking.table.participants_count', { count: String(data.total_entries) })}
            </span>
          </div>
        ) : null}
        {error && !data ? (
          <Notice
            tone="error"
            title={t('ranking.table.load_error_title')}
            action={
              <Button size="sm" onClick={() => setRetryTick((v) => v + 1)}>
                {t('ranking.action.refresh')}
              </Button>
            }
          >
            {error}
          </Notice>
        ) : loading && !data ? (
          <div className="ranking-loading-placeholder" />
        ) : (
          <RankingBoardList
            board={board}
            entries={entries}
            isSelfListed={Boolean(myClientId && entries.some((entry) => entry.client_id === myClientId))}
            leaderMetric={entries[0]?.metric}
            myClientId={myClientId}
            myEntry={data?.my_entry ?? null}
            emptyText={t('ranking.table.empty_title')}
          />
        )}
      </div>
    </Dialog>
  );
}
