import { memo, useEffect, useState } from 'react';
import { useI18n } from '../../i18n';
import { cooldownReasonKey } from '../../services/authFileHealth';
import { formatCachedDate } from '../../services/intlCache';
import { formatRoutingCooldownShort, routingActiveCooldown, type RoutingCooldown, type RoutingCooldownCause } from '../../services/usageRouting';

type Translator = ReturnType<typeof useI18n>['t'];
const UNIT_KEYS = { s: 'ui.liveRouting.unitS', min: 'ui.liveRouting.unitMin', h: 'ui.liveRouting.unitH' } as const;
const COOLDOWN_TIME_OPTS: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' };

const causeLabel = (t: Translator, cause: RoutingCooldownCause): string =>
  t(cause === 'quota' ? 'ui.liveRouting.quotaExceeded' : cause === 'rate_limit' ? 'ui.liveRouting.rateLimited' : 'ui.liveRouting.resting');

function backAt(t: Translator, cause: string, untilAtMs: number) {
  return t('ui.liveRouting.backAt', { cause, time: formatCachedDate('en-GB', untilAtMs, COOLDOWN_TIME_OPTS) });
}

export function modelCooldownUntilText(t: Translator, reason: string, untilAtMs: number): string {
  const cause = reason === 'rate_limit' ? causeLabel(t, 'rate_limit') : t(cooldownReasonKey(reason));
  return backAt(t, cause, untilAtMs);
}

/** Formats a cooldown's cause and recovery clock time (HH:MM) for static compact-card readouts. */
export function cooldownUntilText(t: Translator, cooldown: RoutingCooldown, nowMs: number): string {
  const active = routingActiveCooldown(cooldown, nowMs);
  if (!active) return '';
  return backAt(t, causeLabel(t, active.cause), active.untilAtMs);
}

function useCooldownNow(initialNowMs: number, cooldown: RoutingCooldown): number {
  const [tickNow, setTickNow] = useState(initialNowMs);
  useEffect(() => { setTickNow(initialNowMs); }, [initialNowMs]);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const arm = (refNow: number) => {
      const active = routingActiveCooldown(cooldown, refNow);
      if (active) timer = setTimeout(schedule, active.remainingSeconds <= 120 ? 1_000 : 15_000);
    };
    const schedule = () => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      const current = Date.now();
      setTickNow(current);
      arm(current);
    };
    const onVisibility = () => {
      if (timer !== undefined) { clearTimeout(timer); timer = undefined; }
      if (typeof document === 'undefined' || document.visibilityState === 'visible') schedule();
    };
    arm(initialNowMs);
    if (typeof document !== 'undefined') document.addEventListener('visibilitychange', onVisibility);
    return () => {
      if (timer !== undefined) clearTimeout(timer);
      if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [cooldown, initialNowMs]);
  return tickNow;
}

export const CooldownLabel = memo(function CooldownLabel({ cooldown, nowMs }: { cooldown: RoutingCooldown; nowMs: number }) {
  const { t } = useI18n();
  const active = routingActiveCooldown(cooldown, useCooldownNow(nowMs, cooldown));
  if (!active) return null;
  const formatted = formatRoutingCooldownShort(active.remainingSeconds);
  return (
    <span className="live-routing-cooldown">
      <span className="live-routing-cooldown-pip" aria-hidden="true" />
      <span>{t('ui.liveRouting.backIn', { cause: causeLabel(t, active.cause), value: formatted.value, unit: t(UNIT_KEYS[formatted.unit]) })}</span>
    </span>
  );
});
