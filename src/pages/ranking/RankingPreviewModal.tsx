import { useEffect, useMemo, useState } from 'react';
import { Button } from '../../components/Button';
import { Dialog } from '../../components/Dialog';
import { EmptyState } from '../../components/EmptyState';
import { Notice } from '../../components/Notice';
import { SegmentedControl } from '../../components/SegmentedControl';
import { useI18n } from '../../i18n';
import { getRankingPreview } from '../../services/ranking';
import {
  computePreviewModelShares,
  formatRankingCount,
  formatRankingDuration,
  formatRankingExactCount,
  parseRankingRpcError,
  type PreviewModelShare,
  type RankingPreviewSnapshot,
} from '../../types/ranking';
import { resolveRankingClient } from './RankingClients';

export function RankingPreviewRows({ shares }: { shares: readonly PreviewModelShare[] }) {
  const { t, locale } = useI18n();
  return (
    <ul className="ranking-preview-list" data-testid="ranking-preview-list">
      {shares.map(({ item, barRatio, sharePercent }) => (
        <li key={item.model} className="ranking-preview-row">
          <span className="ranking-preview-model" title={item.model}>{item.model}</span>
          <span className="ranking-preview-volume">
            <span title={formatRankingExactCount(item.total_tokens)}>
              {formatRankingCount(item.total_tokens, locale)}
            </span>
            <span className="ranking-preview-share">{sharePercent}</span>
          </span>
          <span className="ranking-preview-bar" aria-hidden="true">
            <span style={{ transform: `scaleX(${barRatio})` }} />
          </span>
          <div className="ranking-preview-meta">
            <span>{`${t('ranking.table.requests')} ${formatRankingExactCount(item.request_count)}`}</span>
            {item.ttft_avg_ms !== null ? (
              <span>{`${t('ranking.table.ttft')} ${formatRankingDuration(item.ttft_avg_ms)}`}</span>
            ) : null}
            {item.latency_avg_ms !== null ? (
              <span>{`${t('ranking.table.latency')} ${formatRankingDuration(item.latency_avg_ms)}`}</span>
            ) : null}
          </div>
        </li>
      ))}
    </ul>
  );
}

export function RankingPreviewModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t, locale } = useI18n();
  const [previewDay, setPreviewDay] = useState<'today' | 'yesterday'>('today');
  const [preview, setPreview] = useState<RankingPreviewSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [retryTick, setRetryTick] = useState(0);

  useEffect(() => {
    if (!open) return undefined;
    let cancelled = false;
    setLoading(true);
    setError(null);
    void getRankingPreview(previewDay)
      .then((res) => {
        if (!cancelled) setPreview(res);
      })
      .catch((err) => {
        if (!cancelled) setError(parseRankingRpcError(err).message);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, previewDay, retryTick]);

  const previewClient = preview?.reporting_client ? resolveRankingClient(preview.reporting_client) : undefined;
  const previewShares = useMemo(
    () => computePreviewModelShares(preview?.items ?? []),
    [preview?.items],
  );

  if (!open) return null;

  return (
    <Dialog
      size="lg"
      scrollable
      title={t('ranking.drawer.preview_section')}
      onClose={onClose}
      dismissOnBackdrop
      data-testid="ranking-preview-modal"
    >
      <div className="ranking-preview">
        <div className="ranking-preview-bar-row">
          <SegmentedControl<'today' | 'yesterday'>
            value={previewDay}
            onChange={setPreviewDay}
            items={[
              { value: 'today', label: t('ranking.periods.today') },
              { value: 'yesterday', label: t('ranking.periods.yesterday') },
            ]}
            data-testid="ranking-preview-day-tabs"
          />
          {preview ? (
            <div className="ranking-meta-line">
              <span>{preview.utc_day}</span>
              <span>·</span>
              <span>{`${t('ranking.table.tokens')} ${formatRankingCount(String(preview.total_tokens), locale)}`}</span>
              {previewClient ? (
                <>
                  <span>·</span>
                  <span>{t('ranking.drawer.preview_client', { client: previewClient.name })}</span>
                </>
              ) : null}
              <span>·</span>
              <span>
                {preview.is_detail_retained
                  ? t('ranking.drawer.preview_source_events')
                  : t('ranking.drawer.preview_pruned')}
              </span>
            </div>
          ) : null}
        </div>

        <div className="ranking-preview-body" data-fetching={loading && preview ? 'true' : undefined}>
          {error && !preview ? (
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
          ) : loading && !preview ? (
            <div className="ranking-loading-placeholder" />
          ) : previewShares.length > 0 ? (
            <RankingPreviewRows shares={previewShares} />
          ) : (
            <EmptyState variant="compact" title={t('ranking.drawer.preview_empty')} />
          )}
        </div>
      </div>
    </Dialog>
  );
}
