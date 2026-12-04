import { useEffect, useRef, useState } from 'react';
import { onUsageRecordsUpdated } from '../services/events';
import {
  loadHomeOverview,
  loadHomeUsage,
  reconcileHomeModels,
  type HomeOverviewSnapshot,
  type HomeUsageSummary,
} from '../services/homeOverview';
import { createRefreshScheduler } from '../services/refreshScheduler';
import { usagePreferences } from '../services/usagePreferences';
import {
  isSameUsageRangeSelection,
  isUsageRangePreferenceKey,
  loadUsageRangeSelection,
  type UsageRangeSelection,
} from '../services/usageRange';
import { pollWhileActive, windowActivity } from '../services/windowActivity';

type LatestUsageState = {
  scope: string;
  id: number;
  usage: HomeUsageSummary | null;
  error?: string;
};

export function useHomeOverview(coreReady: boolean, contextKey: string) {
  const [state, setState] = useState<{ scope: string; snapshot: HomeOverviewSnapshot } | null>(null);
  const [loading, setLoading] = useState(true);
  const [revision, setRevision] = useState(0);
  const [usageRange, setUsageRange] = useState<UsageRangeSelection>(loadUsageRangeSelection);
  const usageRangeRef = useRef<UsageRangeSelection>(usageRange);
  const usageRequestIdRef = useRef(0);
  const latestUsageRef = useRef<LatestUsageState | null>(null);
  const scope = `${coreReady}:${contextKey}`;

  useEffect(() => {
    let active = true;
    let inFlight = false;
    let unlistenUsage: (() => void) | null = null;
    const usageScheduler = createRefreshScheduler(1_000);

    // 仅刷新用量统计卡片，避免高频请求事件反复拉取凭证与模型目录
    const refreshUsageOnly = async () => {
      const requestId = ++usageRequestIdRef.current;
      const selection = usageRangeRef.current;
      try {
        const usage = await loadHomeUsage(Date.now(), selection);
        if (!active || requestId !== usageRequestIdRef.current) return;
        latestUsageRef.current = { scope, id: requestId, usage };
        setState((previous) => {
          if (!previous || previous.scope !== scope) return previous;
          const nextErrors = { ...previous.snapshot.errors };
          delete nextErrors.usage;
          return {
            scope,
            snapshot: {
              ...previous.snapshot,
              usage,
              errors: nextErrors,
            },
          };
        });
      } catch (error) {
        if (!active || requestId !== usageRequestIdRef.current) return;
        const message = error instanceof Error ? error.message : String(error);
        latestUsageRef.current = { scope, id: requestId, usage: null, error: message };
        setState((previous) => {
          if (!previous || previous.scope !== scope) return previous;
          return {
            scope,
            snapshot: {
              ...previous.snapshot,
              usage: null,
              errors: {
                ...previous.snapshot.errors,
                usage: message,
              },
            },
          };
        });
      }
    };

    const scheduleUsageRefresh = (immediate = false) => {
      if (!active || !windowActivity.active()) return;
      void usageScheduler.schedule(refreshUsageOnly, immediate);
    };

    const syncUsageRange = () => {
      const next = loadUsageRangeSelection();
      if (isSameUsageRangeSelection(usageRangeRef.current, next)) return;
      usageRangeRef.current = next;
      if (active) setUsageRange(next);
      scheduleUsageRefresh(true);
    };

    const load = async (showLoading = false) => {
      if (inFlight) return;
      inFlight = true;
      if (showLoading) setLoading(true);
      const requestId = ++usageRequestIdRef.current;
      const selection = usageRangeRef.current;
      try {
        const snapshot = await loadHomeOverview(coreReady, Date.now(), selection);
        if (!active) return;
        const latestUsage = latestUsageRef.current;
        const hasNewerUsage = latestUsage !== null
          && latestUsage.scope === scope
          && latestUsage.id > requestId;
        const resolvedUsage = hasNewerUsage ? latestUsage.usage : snapshot.usage;
        const resolvedErrors = { ...snapshot.errors };
        if (hasNewerUsage) {
          if (latestUsage.error) resolvedErrors.usage = latestUsage.error;
          else delete resolvedErrors.usage;
        } else {
          latestUsageRef.current = {
            scope,
            id: requestId,
            usage: snapshot.usage,
            error: snapshot.errors.usage,
          };
        }
        setState((previous) => ({
          scope,
          snapshot: {
            ...snapshot,
            usage: resolvedUsage,
            errors: resolvedErrors,
            models: previous?.scope === scope
              ? reconcileHomeModels(previous.snapshot.models, snapshot.models)
              : snapshot.models,
          },
        }));
      } finally {
        inFlight = false;
        if (active) setLoading(false);
      }
    };

    // 挂载或上下文切换时先对齐一次最新时间范围偏好
    const currentSelection = loadUsageRangeSelection();
    if (!isSameUsageRangeSelection(usageRangeRef.current, currentSelection)) {
      usageRangeRef.current = currentSelection;
      setUsageRange(currentSelection);
    }

    setLoading(true);
    const unsubscribePreferences = usagePreferences.subscribe((key) => {
      if (isUsageRangePreferenceKey(key)) syncUsageRange();
    });
    const onStorage = (event: StorageEvent) => {
      if (event.key === null || isUsageRangePreferenceKey(event.key)) {
        usagePreferences.syncFromStorage(event.key);
        syncUsageRange();
      }
    };
    window.addEventListener('storage', onStorage);
    onUsageRecordsUpdated(() => {
      scheduleUsageRefresh(false);
    })
      .then((stop) => {
        if (!active) stop();
        else unlistenUsage = stop;
      })
      .catch(() => {});

    const stopPolling = pollWhileActive(
      () => { void load(); },
      60_000,
      () => usageScheduler.cancelPending(),
    );

    return () => {
      active = false;
      unsubscribePreferences();
      window.removeEventListener('storage', onStorage);
      unlistenUsage?.();
      usageScheduler.cancelPending();
      stopPolling();
    };
  }, [coreReady, scope, revision]);

  return {
    snapshot: state?.scope === scope ? state.snapshot : null,
    usageRange,
    loading,
    refresh: () => setRevision((value) => value + 1),
  };
}
