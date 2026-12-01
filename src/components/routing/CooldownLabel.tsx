import { memo, useEffect, useState } from 'react';
import { useI18n } from '../../i18n';
import {
  formatRoutingCooldownShort,
  routingActiveCooldown,
  type RoutingCooldown,
  type RoutingCooldownCause,
} from '../../services/usageRouting';

type Translator = ReturnType<typeof useI18n>['t'];

const UNIT_KEYS = {
  s: 'ui.liveRouting.unitS',
  min: 'ui.liveRouting.unitMin',
  h: 'ui.liveRouting.unitH',
} as const;

function causeLabel(t: Translator, cause: RoutingCooldownCause): string {
  if (cause === 'quota') return t('ui.liveRouting.quotaExceeded');
  if (cause === 'rate_limit') return t('ui.liveRouting.rateLimited');
  return t('ui.liveRouting.resting');
}

/**
 * Formats a cooldown's cause and recovery clock time (HH:MM) for static
 * compact-card readouts so the text remains truthful while the tooltip stays open.
 */
export function cooldownUntilText(t: Translator, cooldown: RoutingCooldown, nowMs: number): string {
  const active = routingActiveCooldown(cooldown, nowMs);
  if (!active) return '';
  const time = new Intl.DateTimeFormat('en-GB', {
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  }).format(active.untilAtMs);
  return t('ui.liveRouting.backAt', { cause: causeLabel(t, active.cause), time });
}

/**
 * Local visibility-aware ticker scoped strictly to mounted cooldown labels so
 * the parent `RoutingMap` never re-renders every second just to tick a countdown.
 */
function useCooldownNow(initialNowMs: number, cooldown: RoutingCooldown): number {
  const [tickNow, setTickNow] = useState(initialNowMs);

  useEffect(() => {
    setTickNow(initialNowMs);
  }, [initialNowMs]);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const schedule = () => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      const current = Date.now();
      setTickNow(current);
      const active = routingActiveCooldown(cooldown, current);
      if (!active) return;
      const stepMs = active.remainingSeconds <= 120 ? 1_000 : 15_000;
      timer = setTimeout(schedule, stepMs);
    };
    const onVisibility = () => {
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
      if (typeof document === 'undefined' || document.visibilityState === 'visible') {
        schedule();
      }
    };
    const active = routingActiveCooldown(cooldown, initialNowMs);
    if (active) {
      const stepMs = active.remainingSeconds <= 120 ? 1_000 : 15_000;
      timer = setTimeout(schedule, stepMs);
    }
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', onVisibility);
    }
    return () => {
      if (timer !== undefined) clearTimeout(timer);
      if (typeof document !== 'undefined') {
        document.removeEventListener('visibilitychange', onVisibility);
      }
    };
  }, [cooldown, initialNowMs]);

  return tickNow;
}

/**
 * Inline status pip + warning countdown for a resting credential card.
 */
export const CooldownLabel = memo(function CooldownLabel({
  cooldown,
  nowMs,
}: {
  cooldown: RoutingCooldown;
  nowMs: number;
}) {
  const { t } = useI18n();
  const liveNowMs = useCooldownNow(nowMs, cooldown);
  const active = routingActiveCooldown(cooldown, liveNowMs);
  if (!active) return null;
  const formatted = formatRoutingCooldownShort(active.remainingSeconds);
  return (
    <span className="live-routing-cooldown">
      <span className="live-routing-cooldown-pip" aria-hidden="true" />
      <span>
        {t('ui.liveRouting.backIn', {
          cause: causeLabel(t, active.cause),
          value: formatted.value,
          unit: t(UNIT_KEYS[formatted.unit]),
        })}
      </span>
    </span>
  );
});
