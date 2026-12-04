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

export type HomeOverviewSnapshotState = {
  scope: string;
  snapshot: HomeOverviewSnapshot;
};

type LatestUsageState = {
  scope: string;
  id: number;
  selection: UsageRangeSelection;
  usage: HomeUsageSummary | null;
  error?: string;
};

type RefBox<T> = { current: T };

type HomeOverviewControllerOptions = {
  coreReady: boolean;
  scope: string;
  usageRangeRef: RefBox<UsageRangeSelection>;
  usageRequestIdRef?: RefBox<number>;
  latestUsageRef?: RefBox<LatestUsageState | null>;
  loadRangeSelection?: () => UsageRangeSelection;
  loadOverview?: typeof loadHomeOverview;
  loadUsage?: typeof loadHomeUsage;
  subscribePreferences?: (listener: (key?: string) => void) => () => void;
  syncPreferencesFromStorage?: (key?: string | null) => void;
  subscribeUsageUpdated?: (handler: () => void) => Promise<() => void>;
  startPolling?: (refresh: () => void, intervalMs: number, pause: () => void) => () => void;
  isWindowActive?: () => boolean;
  addStorageListener?: (listener: (event: StorageEvent) => void) => () => void;
  createScheduler?: (minIntervalMs?: number) => ReturnType<typeof createRefreshScheduler>;
  now?: () => number;
  pollIntervalMs?: number;
  usageRefreshMinIntervalMs?: number;
  onSnapshot: (
    updater: (previous: HomeOverviewSnapshotState | null) => HomeOverviewSnapshotState | null,
  ) => void;
  onUsageRange: (next: UsageRangeSelection) => void;
  onLoading: (loading: boolean) => void;
};

function subscribeLocalStorageEvents(listener: (event: StorageEvent) => void): () => void {
  if (typeof window === 'undefined' || typeof window.addEventListener !== 'function') {
    return () => {};
  }
  const onStorage = (event: StorageEvent) => {
    if (event.storageArea && event.storageArea !== window.localStorage) return;
    listener(event);
  };
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener('storage', onStorage);
  };
}

/** 协调首页概览的轮询、使用记录范围同步、跨标签页同步与实时用量刷新 */
export function createHomeOverviewController(options: HomeOverviewControllerOptions) {
  const {
    coreReady,
    scope,
    usageRangeRef,
    usageRequestIdRef = { current: 0 },
    latestUsageRef = { current: null },
    loadRangeSelection = loadUsageRangeSelection,
    loadOverview = loadHomeOverview,
    loadUsage = loadHomeUsage,
    subscribePreferences = (listener) => usagePreferences.subscribe(listener),
    syncPreferencesFromStorage = (key) => usagePreferences.syncFromStorage(key),
    subscribeUsageUpdated = onUsageRecordsUpdated,
    startPolling = pollWhileActive,
    isWindowActive = () => windowActivity.active(),
    addStorageListener = subscribeLocalStorageEvents,
    createScheduler = createRefreshScheduler,
    now = () => Date.now(),
    pollIntervalMs = 60_000,
    usageRefreshMinIntervalMs = 1_000,
    onSnapshot,
    onUsageRange,
    onLoading,
  } = options;

  let active = true;
  let inFlight = false;
  let pendingRangeSync = false;
  let unlistenUsage: (() => void) | null = null;
  const usageScheduler = createScheduler(usageRefreshMinIntervalMs);

  // 仅刷新用量统计卡片，避免高频请求事件反复拉取凭证与模型目录
  const refreshUsageOnly = async () => {
    pendingRangeSync = false;
    const requestId = ++usageRequestIdRef.current;
    const selection = usageRangeRef.current;
    try {
      const usage = await loadUsage(now(), selection);
      if (
        !active
        || requestId !== usageRequestIdRef.current
        || !isSameUsageRangeSelection(selection, usageRangeRef.current)
      ) return;
      latestUsageRef.current = { scope, id: requestId, selection, usage };
      onSnapshot((previous) => {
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
      if (
        !active
        || requestId !== usageRequestIdRef.current
        || !isSameUsageRangeSelection(selection, usageRangeRef.current)
      ) return;
      const message = error instanceof Error ? error.message : String(error);
      latestUsageRef.current = { scope, id: requestId, selection, usage: null, error: message };
      onSnapshot((previous) => {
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
    if (!active || !isWindowActive()) return false;
    void usageScheduler.schedule(refreshUsageOnly, immediate);
    return true;
  };

  const syncUsageRange = () => {
    const next = loadRangeSelection();
    if (isSameUsageRangeSelection(usageRangeRef.current, next)) return;
    usageRangeRef.current = next;
    // 立即使所有在途的旧范围查询失效，防止调度器排队期间旧响应覆盖新范围下的展示
    usageRequestIdRef.current += 1;
    if (active) onUsageRange(next);
    pendingRangeSync = !scheduleUsageRefresh(true);
  };

  const load = async (showLoading = false) => {
    if (inFlight) return;
    inFlight = true;
    pendingRangeSync = false;
    if (showLoading) onLoading(true);
    const requestId = ++usageRequestIdRef.current;
    const selection = usageRangeRef.current;
    try {
      const snapshot = await loadOverview(coreReady, now(), selection);
      if (!active) return;
      const currentSelection = usageRangeRef.current;
      const usageMatchesSelection = isSameUsageRangeSelection(selection, currentSelection);
      const latestUsage = latestUsageRef.current;
      const hasNewerMatchingUsage = latestUsage !== null
        && latestUsage.scope === scope
        && latestUsage.id > requestId
        && isSameUsageRangeSelection(latestUsage.selection, currentSelection);
      const usageSuperseded = !usageMatchesSelection || requestId < usageRequestIdRef.current;

      if (!hasNewerMatchingUsage && !usageSuperseded) {
        latestUsageRef.current = {
          scope,
          id: requestId,
          selection,
          usage: snapshot.usage,
          error: snapshot.errors.usage,
        };
      }

      onSnapshot((previous) => {
        const sameScope = previous?.scope === scope;
        let resolvedUsage: HomeUsageSummary | null;
        const resolvedErrors = { ...snapshot.errors };
        if (hasNewerMatchingUsage) {
          resolvedUsage = latestUsage.usage;
          if (latestUsage.error) resolvedErrors.usage = latestUsage.error;
          else delete resolvedErrors.usage;
        } else if (usageSuperseded) {
          if (sameScope && usageMatchesSelection) {
            resolvedUsage = previous.snapshot.usage;
            if (previous.snapshot.errors.usage) resolvedErrors.usage = previous.snapshot.errors.usage;
            else delete resolvedErrors.usage;
          } else if (usageMatchesSelection) {
            resolvedUsage = snapshot.usage;
          } else {
            // 范围已切换且新范围用量请求尚未完成：避免旧范围数据或错误短暂出现在新标题下
            resolvedUsage = null;
            delete resolvedErrors.usage;
          }
        } else {
          resolvedUsage = snapshot.usage;
        }

        return {
          scope,
          snapshot: {
            ...snapshot,
            usage: resolvedUsage,
            errors: resolvedErrors,
            models: sameScope
              ? reconcileHomeModels(previous.snapshot.models, snapshot.models)
              : snapshot.models,
          },
        };
      });
    } finally {
      inFlight = false;
      if (active) {
        onLoading(false);
        if (pendingRangeSync && isWindowActive()) {
          pendingRangeSync = false;
          scheduleUsageRefresh(true);
        }
      }
    }
  };

  // 挂载或上下文切换时先对齐一次最新时间范围偏好
  const currentSelection = loadRangeSelection();
  if (!isSameUsageRangeSelection(usageRangeRef.current, currentSelection)) {
    usageRangeRef.current = currentSelection;
    onUsageRange(currentSelection);
  }

  onLoading(true);
  const unsubscribePreferences = subscribePreferences((key) => {
    if (isUsageRangePreferenceKey(key)) syncUsageRange();
  });
  const removeStorageListener = addStorageListener((event) => {
    if (event.key === null || isUsageRangePreferenceKey(event.key)) {
      syncPreferencesFromStorage(event.key);
      syncUsageRange();
    }
  });
  subscribeUsageUpdated(() => {
    scheduleUsageRefresh(false);
  })
    .then((stop) => {
      if (!active) stop();
      else unlistenUsage = stop;
    })
    .catch(() => {});

  const stopPolling = startPolling(
    () => { void load(); },
    pollIntervalMs,
    () => usageScheduler.cancelPending(),
  );

  return {
    dispose() {
      active = false;
      unsubscribePreferences();
      removeStorageListener();
      unlistenUsage?.();
      usageScheduler.cancelPending();
      stopPolling();
    },
  };
}

export function useHomeOverview(coreReady: boolean, contextKey: string) {
  const [state, setState] = useState<HomeOverviewSnapshotState | null>(null);
  const [loading, setLoading] = useState(true);
  const [revision, setRevision] = useState(0);
  const [usageRange, setUsageRange] = useState<UsageRangeSelection>(loadUsageRangeSelection);
  const usageRangeRef = useRef<UsageRangeSelection>(usageRange);
  const usageRequestIdRef = useRef(0);
  const latestUsageRef = useRef<LatestUsageState | null>(null);
  const scope = `${coreReady}:${contextKey}`;

  useEffect(() => {
    const controller = createHomeOverviewController({
      coreReady,
      scope,
      usageRangeRef,
      usageRequestIdRef,
      latestUsageRef,
      onSnapshot: setState,
      onUsageRange: setUsageRange,
      onLoading: setLoading,
    });
    return () => controller.dispose();
  }, [coreReady, scope, revision]);

  return {
    snapshot: state?.scope === scope ? state.snapshot : null,
    usageRange,
    loading,
    refresh: () => setRevision((value) => value + 1),
  };
}
