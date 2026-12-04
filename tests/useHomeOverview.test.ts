import { describe, expect, it } from 'bun:test';
import {
  createHomeOverviewController,
  type HomeOverviewSnapshotState,
} from '../src/pages/useHomeOverview';
import type { HomeOverviewSnapshot, HomeUsageSummary } from '../src/services/homeOverview';
import { UsagePreferences } from '../src/services/usagePreferences';
import {
  USAGE_CUSTOM_END_KEY,
  USAGE_CUSTOM_START_KEY,
  USAGE_RANGE_KEY,
  type UsageRangeSelection,
} from '../src/services/usageRange';

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeUsage(totalRequests: number): HomeUsageSummary {
  return {
    totalRequests,
    successCount: totalRequests,
    failureCount: 0,
    canceledCount: 0,
    successRate: totalRequests > 0 ? 100 : null,
  };
}

function makeSnapshot(totalRequests: number, models = [{ name: 'gpt-5' }]): HomeOverviewSnapshot {
  return {
    usage: makeUsage(totalRequests),
    credentials: { total: 2, available: 2, unavailable: 0, unknown: 0 },
    providerKeys: 1,
    models,
    errors: {},
  };
}

function createMemoryStorage(initial: Record<string, string> = {}): Storage {
  const values = new Map(Object.entries(initial));
  return {
    get length() { return values.size; },
    key: (index) => [...values.keys()][index] ?? null,
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => { values.set(key, value); },
    removeItem: (key) => { values.delete(key); },
    clear: () => values.clear(),
  };
}

const flushMicrotasks = async () => {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
};

describe('home overview controller synchronization', () => {
  it('discards an in-flight stale range refresh when the usage range changes while the scheduler is busy', async () => {
    let currentRange: UsageRangeSelection = { range: 'all', customStart: '', customEnd: '' };
    const prefListeners = new Set<(key?: string) => void>();
    let emitUsageUpdated: () => void = () => {};
    let state: HomeOverviewSnapshotState | null = null;
    let observedRange = currentRange;

    const overviewCalls: UsageRangeSelection[] = [];
    const usageCalls: Array<{ selection: UsageRangeSelection; gate: ReturnType<typeof deferred<HomeUsageSummary>> }> = [];

    const controller = createHomeOverviewController({
      coreReady: true,
      scope: 'true:ctx',
      usageRangeRef: { current: currentRange },
      loadRangeSelection: () => currentRange,
      loadOverview: async (_coreReady, _nowMs, selection) => {
        overviewCalls.push(selection!);
        return makeSnapshot(100);
      },
      loadUsage: (_nowMs, selection) => {
        const gate = deferred<HomeUsageSummary>();
        usageCalls.push({ selection: selection!, gate });
        return gate.promise;
      },
      subscribePreferences: (listener) => {
        prefListeners.add(listener);
        return () => { prefListeners.delete(listener); };
      },
      syncPreferencesFromStorage: () => {},
      subscribeUsageUpdated: async (handler) => {
        emitUsageUpdated = handler;
        return () => {};
      },
      startPolling: (refresh) => {
        refresh();
        return () => {};
      },
      isWindowActive: () => true,
      addStorageListener: () => () => {},
      usageRefreshMinIntervalMs: 0,
      onSnapshot: (updater) => { state = updater(state); },
      onUsageRange: (next) => { observedRange = next; },
      onLoading: () => {},
    });

    await flushMicrotasks();
    expect(overviewCalls).toEqual([{ range: 'all', customStart: '', customEnd: '' }]);
    expect(state?.snapshot.usage?.totalRequests).toBe(100);

    // 高频事件先触发一次较慢的 all 范围刷新，占住调度器 running 状态
    emitUsageUpdated();
    await flushMicrotasks();
    expect(usageCalls).toHaveLength(1);
    expect(usageCalls[0].selection.range).toBe('all');

    // 在途请求尚未完成时切换时间范围到 4h
    currentRange = { range: '4h', customStart: '', customEnd: '' };
    prefListeners.forEach((listener) => listener(USAGE_RANGE_KEY));
    expect(observedRange.range).toBe('4h');

    // 旧的 all 范围响应随后返回，必须被丢弃而不覆写 4h 标题下的数值
    usageCalls[0].gate.resolve(makeUsage(999));
    await flushMicrotasks();
    expect(state?.snapshot.usage?.totalRequests).toBe(100);

    // 排队的 4h 刷新随即启动并返回准确结果，且不会重复触发整页 loadOverview
    expect(usageCalls).toHaveLength(2);
    expect(usageCalls[1].selection.range).toBe('4h');
    usageCalls[1].gate.resolve(makeUsage(12));
    await flushMicrotasks();

    expect(state?.snapshot.usage?.totalRequests).toBe(12);
    expect(overviewCalls).toHaveLength(1);
    controller.dispose();
  });

  it('prevents an older loadOverview response from overwriting a newer range selection in either completion order', async () => {
    for (const order of ['load-first', 'usage-first'] as const) {
      let currentRange: UsageRangeSelection = { range: '24h', customStart: '', customEnd: '' };
      const prefListeners = new Set<(key?: string) => void>();
      let state: HomeOverviewSnapshotState | null = null;

      const initialOverview = deferred<HomeOverviewSnapshot>();
      const rangeUsage = deferred<HomeUsageSummary>();
      const usageCalls: UsageRangeSelection[] = [];

      const controller = createHomeOverviewController({
        coreReady: true,
        scope: 'true:ctx',
        usageRangeRef: { current: currentRange },
        loadRangeSelection: () => currentRange,
        loadOverview: () => initialOverview.promise,
        loadUsage: (_nowMs, selection) => {
          usageCalls.push(selection!);
          return rangeUsage.promise;
        },
        subscribePreferences: (listener) => {
          prefListeners.add(listener);
          return () => { prefListeners.delete(listener); };
        },
        syncPreferencesFromStorage: () => {},
        subscribeUsageUpdated: async () => () => {},
        startPolling: (refresh) => {
          refresh();
          return () => {};
        },
        isWindowActive: () => true,
        addStorageListener: () => () => {},
        usageRefreshMinIntervalMs: 0,
        onSnapshot: (updater) => { state = updater(state); },
        onUsageRange: () => {},
        onLoading: () => {},
      });

      // 首次 loadOverview 尚未返回期间，时间范围切到 7d
      currentRange = { range: '7d', customStart: '', customEnd: '' };
      prefListeners.forEach((listener) => listener(USAGE_RANGE_KEY));
      await flushMicrotasks();
      expect(usageCalls).toEqual([{ range: '7d', customStart: '', customEnd: '' }]);

      if (order === 'load-first') {
        initialOverview.resolve(makeSnapshot(24));
        await flushMicrotasks();
        // 旧 24h 的用量数据不得显示在 7d 下，且不触发重复的 7d 查询
        expect(state?.snapshot.usage).toBeNull();
        expect(usageCalls).toHaveLength(1);

        rangeUsage.resolve(makeUsage(70));
        await flushMicrotasks();
        expect(state?.snapshot.usage?.totalRequests).toBe(70);
      } else {
        rangeUsage.resolve(makeUsage(70));
        await flushMicrotasks();

        initialOverview.resolve(makeSnapshot(24));
        await flushMicrotasks();
        expect(state?.snapshot.usage?.totalRequests).toBe(70);
      }

      controller.dispose();
    }
  });

  it('throttles usage-updated bursts without reloading credentials or changing model references', async () => {
    const initialModels = [{ name: 'claude-sonnet-4-6' }];
    let emitUsageUpdated: () => void = () => {};
    let state: HomeOverviewSnapshotState | null = null;
    let overviewCount = 0;
    const usageGates: Array<ReturnType<typeof deferred<HomeUsageSummary>>> = [];

    const controller = createHomeOverviewController({
      coreReady: true,
      scope: 'true:ctx',
      usageRangeRef: { current: { range: '24h', customStart: '', customEnd: '' } },
      loadRangeSelection: () => ({ range: '24h', customStart: '', customEnd: '' }),
      loadOverview: async () => {
        overviewCount += 1;
        return makeSnapshot(5, initialModels);
      },
      loadUsage: () => {
        const gate = deferred<HomeUsageSummary>();
        usageGates.push(gate);
        return gate.promise;
      },
      subscribePreferences: () => () => {},
      syncPreferencesFromStorage: () => {},
      subscribeUsageUpdated: async (handler) => {
        emitUsageUpdated = handler;
        return () => {};
      },
      startPolling: (refresh) => {
        refresh();
        return () => {};
      },
      isWindowActive: () => true,
      addStorageListener: () => () => {},
      usageRefreshMinIntervalMs: 0,
      onSnapshot: (updater) => { state = updater(state); },
      onUsageRange: () => {},
      onLoading: () => {},
    });

    await flushMicrotasks();
    expect(overviewCount).toBe(1);

    // 连续收到 20 次请求完成事件，应合并为当前 1 次 + 尾部 1 次刷新
    for (let index = 0; index < 20; index += 1) {
      emitUsageUpdated();
    }
    await flushMicrotasks();
    expect(usageGates).toHaveLength(1);
    usageGates[0].resolve(makeUsage(15));
    await flushMicrotasks();
    expect(usageGates).toHaveLength(2);
    usageGates[1].resolve(makeUsage(25));
    await flushMicrotasks();

    expect(overviewCount).toBe(1);
    expect(state?.snapshot.usage?.totalRequests).toBe(25);
    expect(state?.snapshot.models).toBe(initialModels);
    controller.dispose();
  });

  it('syncs cross-tab storage updates and catches up after returning from background during an in-flight load', async () => {
    const store = createMemoryStorage({ [USAGE_RANGE_KEY]: '24h' });
    const prefs = new UsagePreferences(() => store);
    await prefs.initialize({ load: async () => ({ [USAGE_RANGE_KEY]: '24h' }), save: async () => {} });

    const readSelection = (): UsageRangeSelection => ({
      range: (prefs.getItem(USAGE_RANGE_KEY) as UsageRangeSelection['range']) ?? '24h',
      customStart: prefs.getItem(USAGE_CUSTOM_START_KEY) ?? '',
      customEnd: prefs.getItem(USAGE_CUSTOM_END_KEY) ?? '',
    });

    let windowIsActive = true;
    let onStorageEvent: ((event: StorageEvent) => void) | null = null;
    let triggerPoll: () => void = () => {};
    let state: HomeOverviewSnapshotState | null = null;
    let observedRange = readSelection();

    const firstLoad = deferred<HomeOverviewSnapshot>();
    const usageCalls: UsageRangeSelection[] = [];

    const controller = createHomeOverviewController({
      coreReady: true,
      scope: 'true:ctx',
      usageRangeRef: { current: observedRange },
      loadRangeSelection: readSelection,
      loadOverview: () => firstLoad.promise,
      loadUsage: async (_nowMs, selection) => {
        usageCalls.push(selection!);
        return makeUsage(selection?.range === '7d' ? 77 : 24);
      },
      subscribePreferences: (listener) => prefs.subscribe(listener),
      syncPreferencesFromStorage: (key) => prefs.syncFromStorage(key),
      subscribeUsageUpdated: async () => () => {},
      startPolling: (refresh) => {
        triggerPoll = refresh;
        refresh();
        return () => {};
      },
      isWindowActive: () => windowIsActive,
      addStorageListener: (listener) => {
        onStorageEvent = listener;
        return () => { onStorageEvent = null; };
      },
      usageRefreshMinIntervalMs: 0,
      onSnapshot: (updater) => { state = updater(state); },
      onUsageRange: (next) => { observedRange = next; },
      onLoading: () => {},
    });

    // 首次 load 仍在途时窗口切至后台，并在另一标签页将范围改为 7d
    windowIsActive = false;
    store.setItem(USAGE_RANGE_KEY, '7d');
    onStorageEvent?.({ key: USAGE_RANGE_KEY } as StorageEvent);
    expect(observedRange.range).toBe('7d');
    expect(usageCalls).toHaveLength(0);

    // 切回前台：此时首次 load 仍在 inFlight，轮询回调会被跳过；待首次 load 完成后应自动补刷 7d
    windowIsActive = true;
    triggerPoll();
    firstLoad.resolve(makeSnapshot(24));
    await flushMicrotasks();

    expect(usageCalls).toEqual([{ range: '7d', customStart: '', customEnd: '' }]);
    expect(state?.snapshot.usage?.totalRequests).toBe(77);
    controller.dispose();
  });
});
