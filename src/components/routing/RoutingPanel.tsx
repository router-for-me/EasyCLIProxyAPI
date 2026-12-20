import { useEffect, useMemo, useState } from 'react';
import { useI18n } from '../../i18n';
import { summarizeAuthFileCooldowns } from '../../services/authFileHealth';
import { onUsageRecordsUpdated } from '../../services/events';
import { managementApi } from '../../services/managementApi';
import { createRefreshScheduler } from '../../services/refreshScheduler';
import { selectedRemoteEndpoint } from '../../services/remoteCpa';
import { getUsageCollectorStatus, getUsageEvents, type UsageRecord } from '../../services/usage';
import {
  buildLiveRouting, ROUTING_WINDOW_MS, routingCooldowns, routingCredentials,
  routingFinishedAt, routingRecordId, type RoutingCooldown, type RoutingCredential,
} from '../../services/usageRouting';
import { pollWhileActive, windowActivity } from '../../services/windowActivity';
import { RoutingSnapshot } from './RoutingSnapshot';
import './RoutingPanel.css';

function nextWindowExpiryDelayMs(records: readonly UsageRecord[], cooldowns: readonly RoutingCooldown[], now: number): number | null {
  let earliest = Infinity;
  for (const r of records) {
    const exp = routingFinishedAt(r) + ROUTING_WINDOW_MS;
    if (exp > now && exp < earliest) earliest = exp;
  }
  for (const c of cooldowns) {
    const rem = summarizeAuthFileCooldowns(c.snapshot, now).earliestSeconds;
    if (rem > 0) earliest = Math.min(earliest, now + rem * 1000);
  }
  return Number.isFinite(earliest) ? Math.max(250, Math.ceil(earliest - now) + 30) : null;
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
    let seen: Set<string> | undefined;
    let visibleSince = Date.now();
    const scheduler = createRefreshScheduler(1_000);

    const refresh = async () => {
      if (disposed || !windowActivity.active()) return;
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
        const fresh = seen ? items.filter((r) => !seen!.has(routingRecordId(r)) && routingFinishedAt(r) >= visibleSince && routingFinishedAt(r) >= received - 12_000) : [];
        seen = new Set(items.map(routingRecordId));
        setRecords(items);
        setPackets(fresh);
        const state = collector.status === 'fulfilled' ? collector.value : null;
        setError(collector.status === 'rejected' ? String(collector.reason) : state?.state === 'disabled' ? t('remote.usageDisabled') : state?.state === 'error' ? state.message : '');
        setUpdated(received);
        setTruncated(events.value.total > 200 && items.length === 200 && routingFinishedAt(items[items.length - 1]) >= received - ROUTING_WINDOW_MS);
      }
      if (creds.status === 'fulfilled') {
        try { setCooldowns(routingCooldowns(creds.value, received)); setCredentials(routingCredentials(creds.value)); setCooldownError(false); }
        catch { setCooldownError(true); setCooldowns([]); setCredentials([]); }
      } else {
        setCooldownError(coreReady); setCooldowns([]); setCredentials([]);
      }
      setNow(received);
    };

    const scheduleRefresh = (immediate = false) => { void scheduler.schedule(refresh, immediate); };
    let stopEvents: (() => void) | undefined;
    void onUsageRecordsUpdated(() => scheduleRefresh(false))
      .then((stop) => { if (disposed) stop(); else stopEvents = stop; })
      .catch(() => {});

    const stopPolling = pollWhileActive(
      () => scheduleRefresh(true),
      10_000,
      () => { scheduler.cancelPending(); seen = undefined; visibleSince = Date.now(); setPackets([]); },
    );

    return () => {
      disposed = true;
      scheduler.cancelPending();
      stopPolling();
      stopEvents?.();
    };
  }, [paused, coreReady, t]);

  useEffect(() => {
    if (paused) return undefined;
    const delayMs = nextWindowExpiryDelayMs(records, cooldowns, now);
    if (delayMs === null) return undefined;
    const timer = setTimeout(() => { if (windowActivity.active()) setNow(Date.now()); }, delayMs);
    return () => clearTimeout(timer);
  }, [records, cooldowns, now, paused]);

  const view = useMemo(() => buildLiveRouting(records, cooldowns, now, credentials), [records, cooldowns, now, credentials]);

  return (
    <RoutingSnapshot
      view={view} packets={packets} now={now} paused={paused} loading={updated === null && !error && !paused}
      updated={updated} error={error} cooldownError={cooldownError} truncated={truncated}
      onTogglePause={() => { setPaused((v) => !v); setPackets([]); }}
    />
  );
}
