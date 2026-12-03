import { useEffect, useMemo, useState } from 'react';
import { managementApi } from '../../services/managementApi';
import { useI18n } from '../../i18n';
import { selectedRemoteEndpoint } from '../../services/remoteCpa';
import { getUsageCollectorStatus, getUsageEvents, type UsageRecord } from '../../services/usage';
import { pollWhileActive, windowActivity } from '../../services/windowActivity';
import { onUsageRecordsUpdated } from '../../services/events';
import {
  buildLiveRouting,
  ROUTING_WINDOW_MS,
  routingCooldownSeconds,
  routingCooldowns,
  routingCredentials,
  routingFinishedAt,
  routingRecordId,
  type RoutingCooldown,
  type RoutingCredential,
} from '../../services/usageRouting';
import { RoutingSnapshot } from './RoutingSnapshot';
import './RoutingPanel.css';

function nextWindowExpiryDelayMs(
  records: readonly UsageRecord[],
  cooldowns: readonly RoutingCooldown[],
  now: number,
): number | null {
  let earliest = Infinity;
  for (const record of records) {
    const expiresAt = routingFinishedAt(record) + ROUTING_WINDOW_MS;
    if (expiresAt > now && expiresAt < earliest) earliest = expiresAt;
  }
  for (const cooldown of cooldowns) {
    const remainingSec = routingCooldownSeconds(cooldown, now);
    if (remainingSec > 0) {
      const expiresAt = now + remainingSec * 1000;
      if (expiresAt < earliest) earliest = expiresAt;
    }
  }
  if (!Number.isFinite(earliest)) return null;
  return Math.max(250, Math.ceil(earliest - now) + 30);
}

export function RoutingPanel({ coreReady = true }: { coreReady?: boolean }) {
  const { t } = useI18n();
  const [paused, setPaused] = useState(false);
  const [records, setRecords] = useState<UsageRecord[]>([]);
  const [cooldowns, setCooldowns] = useState<RoutingCooldown[]>([]);
  const [credentials, setCredentials] = useState<RoutingCredential[]>([]);
  const [packets, setPackets] = useState<UsageRecord[]>([]);
  const [now, setNow] = useState(Date.now());
  const [updated, setUpdated] = useState<number | null>(null);
  const [error, setError] = useState('');
  const [cooldownError, setCooldownError] = useState(false);
  const [truncated, setTruncated] = useState(false);

  useEffect(() => {
    if (paused) return undefined;
    let disposed = false;
    let busy = false;
    let seen: Set<string> | undefined;
    let visibleSince = Date.now();

    const refresh = async () => {
      if (busy || disposed || !windowActivity.active()) return;
      busy = true;
      try {
        const [events, creds, collector] = await Promise.allSettled([
          getUsageEvents({ query: { page: 1, page_size: 200 } }),
          coreReady ? managementApi.get<unknown>('/credentials') : Promise.reject(new Error('Core not running')),
          selectedRemoteEndpoint() ? getUsageCollectorStatus() : Promise.resolve(null),
        ]);
        if (disposed || !windowActivity.active()) return;
        const received = Date.now();
        if (events.status === 'rejected') {
          setError(String(events.reason));
          setPackets([]);
        } else {
          const items = events.value.items;
          const fresh = seen
            ? items.filter(
                (record) =>
                  !seen!.has(routingRecordId(record)) &&
                  routingFinishedAt(record) >= visibleSince &&
                  routingFinishedAt(record) >= received - 12_000,
              )
            : [];
          seen = new Set(items.map(routingRecordId));
          setRecords(items);
          setPackets(fresh);
          const state = collector.status === 'fulfilled' ? collector.value : null;
          setError(
            collector.status === 'rejected'
              ? String(collector.reason)
              : state?.state === 'disabled'
                ? t('remote.usageDisabled')
                : state?.state === 'error'
                  ? state.message
                  : '',
          );
          setUpdated(received);
          setTruncated(
            events.value.total > 200 &&
              items.length === 200 &&
              routingFinishedAt(items[items.length - 1]) >= received - ROUTING_WINDOW_MS,
          );
        }
        if (creds.status === 'fulfilled') {
          try {
            setCooldowns(routingCooldowns(creds.value, received));
            setCredentials(routingCredentials(creds.value));
            setCooldownError(false);
          } catch {
            setCooldownError(true);
            setCooldowns([]);
            setCredentials([]);
          }
        } else {
          setCooldownError(coreReady);
          setCooldowns([]);
          setCredentials([]);
        }
        setNow(received);
      } finally {
        busy = false;
      }
    };

    let stopEvents: (() => void) | undefined;
    void onUsageRecordsUpdated(() => {
      void refresh();
    })
      .then((stop) => {
        if (disposed) stop();
        else stopEvents = stop;
      })
      .catch(() => {});

    const stopPolling = pollWhileActive(
      () => {
        void refresh();
      },
      3000,
      () => {
        seen = undefined;
        visibleSince = Date.now();
        setPackets([]);
      },
    );

    return () => {
      disposed = true;
      stopPolling();
      stopEvents?.();
    };
  }, [paused, coreReady, t]);

  useEffect(() => {
    if (paused) return undefined;
    const delayMs = nextWindowExpiryDelayMs(records, cooldowns, now);
    if (delayMs === null) return undefined;
    const timer = setTimeout(() => {
      if (windowActivity.active()) setNow(Date.now());
    }, delayMs);
    return () => clearTimeout(timer);
  }, [records, cooldowns, now, paused]);

  const view = useMemo(
    () => buildLiveRouting(records, cooldowns, now, credentials),
    [records, cooldowns, now, credentials],
  );

  return (
    <RoutingSnapshot
      view={view}
      packets={packets}
      now={now}
      paused={paused}
      loading={updated === null && !error && !paused}
      updated={updated}
      error={error}
      cooldownError={cooldownError}
      truncated={truncated}
      onTogglePause={() => {
        setPaused((value) => !value);
        setPackets([]);
      }}
    />
  );
}
