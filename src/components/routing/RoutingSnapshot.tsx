import { Pause, Play } from 'lucide-react';
import { IconButton } from '../Button';
import { useI18n } from '../../i18n';
import type { buildLiveRouting } from '../../services/usageRouting';
import type { UsageRecord } from '../../services/usage';
import type { RoutingDisplay, RoutingFocus } from '../../services/usageRoutingView';
import { RoutingMap } from './RoutingMap';
import './RoutingPanel.css';

export function RoutingSnapshot({
  view,
  packets,
  now,
  paused = false,
  onTogglePause,
  error,
  cooldownError,
  display,
}: {
  view: ReturnType<typeof buildLiveRouting>;
  packets: UsageRecord[];
  now: number;
  paused?: boolean;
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
  const isLive = !paused && !error;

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
          <span className="live-routing-window">{t('routing.windowBadge')}</span>
        </div>
        <div className="live-routing-actions">
          {view.metrics.requests > 0 ? (
            <span className="live-routing-summary">
              {t('ui.liveRouting.requestsCount', { count: formatNumber(view.metrics.requests) })}
              {view.metrics.failures > 0 ? (
                <span className="live-routing-row-failures">
                  {t('routing.failures', { count: formatNumber(view.metrics.failures) })}
                </span>
              ) : null}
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

      <RoutingMap view={view} packets={packets} now={now} paused={paused} display={display} error={error} />
    </section>
  );
}
