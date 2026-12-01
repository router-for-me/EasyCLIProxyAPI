import { useMemo, type ReactNode } from 'react';
import { Pause, Play } from 'lucide-react';
import { IconButton } from '../Button';
import { EmptyState } from '../EmptyState';
import { useI18n } from '../../i18n';
import { topologyFromLiveView, type buildLiveRouting } from '../../services/usageRouting';
import type { UsageRecord } from '../../services/usage';
import type { RoutingDisplay, RoutingFocus } from '../../services/usageRoutingView';
import { RoutingMap } from './RoutingMap';
import { RoutingMapSkeleton } from './RoutingMapSkeleton';
import './RoutingPanel.css';

/** Renders a localized rate string with its numeric figure highlighted in primary ink. */
function renderRate(sentence: string, figure: string): ReactNode {
  const [before, after = ''] = sentence.split('\u0000');
  return (
    <>
      {before}
      <b>{figure}</b>
      {after}
    </>
  );
}

export function RoutingSnapshot({
  view,
  packets,
  now,
  paused = false,
  loading = false,
  onTogglePause,
  error,
  cooldownError,
  display,
}: {
  view: ReturnType<typeof buildLiveRouting>;
  packets: UsageRecord[];
  now: number;
  paused?: boolean;
  loading?: boolean;
  onTogglePause?: () => void;
  updated?: number | null;
  error?: string;
  cooldownError?: boolean;
  truncated?: boolean;
  initialFocus?: RoutingFocus;
  display?: RoutingDisplay;
  onDisplayChange?: (display: RoutingDisplay) => void;
}) {
  const { t, formatNumber } = useI18n();
  const topology = useMemo(() => topologyFromLiveView(view, now), [view, now]);
  const isLive = !paused && !error;
  const isEmpty = !loading && topology.requests === 0;

  return (
    <section
      className={`panel surface-panel live-routing-panel${paused ? ' paused' : ''}${error ? ' has-error' : ''}`}
      data-testid="dashboard-routing"
      aria-label={t('routing.live')}
    >
      <header className="live-routing-heading">
        <div className="live-routing-title">
          <h2>{t('routing.live')}</h2>
          <span className="live-routing-state" data-testid="routing-live" role="status">
            <span className={`live-routing-dot${isLive ? ' is-live' : ''}`} aria-hidden="true" />
            {t(paused ? 'routing.paused' : error ? 'routing.unavailable' : 'ui.liveRouting.liveBadge')}
          </span>
        </div>
        <div className="live-routing-actions">
          {!loading ? (
            <span className="live-routing-rate" data-testid="routing-rate">
              {renderRate(t('ui.liveRouting.rate', { count: '\u0000' }), formatNumber(topology.requests))}
            </span>
          ) : null}
          {onTogglePause ? (
            <IconButton
              size="xs"
              quiet
              aria-label={t(paused ? 'routing.resume' : 'routing.pause')}
              title={t(paused ? 'routing.resume' : 'routing.pause')}
              onClick={onTogglePause}
            >
              {paused ? <Play size={14} aria-hidden="true" /> : <Pause size={14} aria-hidden="true" />}
            </IconButton>
          ) : null}
        </div>
      </header>

      {error ? (
        <p role="status" className="live-routing-warning">
          {error}
        </p>
      ) : null}
      {cooldownError ? <p className="live-routing-warning">{t('routing.cooldownsUnavailable')}</p> : null}

      <div className="live-routing-body">
        {loading ? (
          <RoutingMapSkeleton />
        ) : isEmpty ? (
          <EmptyState
            variant="compact"
            className="live-routing-quiet"
            testId="routing-empty"
            title={paused ? t('routing.pausedEmpty') : error ? t('routing.unavailable') : t('ui.liveRouting.emptyTitle')}
          >
            {paused || error ? null : t('ui.liveRouting.emptyHint')}
          </EmptyState>
        ) : (
          <RoutingMap
            view={view}
            topology={topology}
            packets={packets}
            now={now}
            paused={paused}
            display={display}
            error={error}
          />
        )}
      </div>
    </section>
  );
}
