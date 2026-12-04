import { afterEach, beforeEach, describe, expect, it } from 'bun:test';
import { translate } from '../src/i18n';
import { UsagePreferences, usagePreferences } from '../src/services/usagePreferences';
import {
  USAGE_CUSTOM_END_KEY,
  USAGE_CUSTOM_START_KEY,
  USAGE_RANGE_KEY,
  buildUsageRangeQuery,
  formatUsageRangePeriod,
  loadUsageRangeSelection,
  saveUsageCustomEnd,
  saveUsageCustomStart,
  saveUsageRange,
} from '../src/services/usageRange';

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

describe('shared usage range preferences and formatting', () => {
  let originalStorage: PropertyDescriptor | undefined;
  let browser: Storage;

  beforeEach(async () => {
    originalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
    browser = createMemoryStorage();
    Object.defineProperty(globalThis, 'localStorage', { configurable: true, get: () => browser });
    await usagePreferences.initialize({ load: async () => ({}), save: async () => {} });
  });

  afterEach(async () => {
    await usagePreferences.flush();
    browser = createMemoryStorage();
    await usagePreferences.initialize({ load: async () => ({}), save: async () => {} });
    if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage);
    else Reflect.deleteProperty(globalThis, 'localStorage');
  });

  it('persists range and custom bounds to usage preferences and restores them across reloads', async () => {
    let disk: Record<string, string> = {};
    const backend = {
      load: async () => ({ ...disk }),
      save: async (values: Record<string, string>) => { disk = { ...values }; },
    };
    await usagePreferences.initialize(backend);
    expect(loadUsageRangeSelection()).toEqual({ range: '24h', customStart: '', customEnd: '' });

    saveUsageRange('custom');
    saveUsageCustomStart('2026-12-01T08:00');
    saveUsageCustomEnd('2026-12-04T20:00');
    await usagePreferences.flush();

    expect(disk).toEqual({
      [USAGE_RANGE_KEY]: 'custom',
      [USAGE_CUSTOM_START_KEY]: '2026-12-01T08:00',
      [USAGE_CUSTOM_END_KEY]: '2026-12-04T20:00',
    });

    browser = createMemoryStorage();
    await usagePreferences.initialize(backend);
    expect(loadUsageRangeSelection()).toEqual({
      range: 'custom',
      customStart: '2026-12-01T08:00',
      customEnd: '2026-12-04T20:00',
    });
  });

  it('falls back to 24h on invalid saved range values', () => {
    usagePreferences.setItem(USAGE_RANGE_KEY, 'invalid-range');
    expect(loadUsageRangeSelection().range).toBe('24h');
  });

  it('builds consistent query bounds for all preset and custom ranges', () => {
    const nowMs = Date.parse('2026-12-04T12:00:00.000Z');
    expect(buildUsageRangeQuery({ range: '4h', customStart: '', customEnd: '' }, nowMs)).toEqual({
      start: '2026-12-04T08:00:00.000Z',
      end: '2026-12-04T12:00:00.000Z',
    });
    expect(buildUsageRangeQuery({ range: '30d', customStart: '', customEnd: '' }, nowMs)).toEqual({
      start: '2026-11-04T12:00:00.000Z',
      end: '2026-12-04T12:00:00.000Z',
    });
    expect(buildUsageRangeQuery({ range: 'all', customStart: '2026-12-01T00:00', customEnd: '' }, nowMs)).toEqual({});
    expect(buildUsageRangeQuery({ range: 'custom', customStart: '', customEnd: '' }, nowMs)).toEqual({
      start: undefined,
      end: undefined,
    });
    expect(buildUsageRangeQuery({ range: 'custom', customStart: 'not-a-date', customEnd: '2026-12-04T10:00' }, nowMs)).toEqual({
      start: undefined,
      end: new Date('2026-12-04T10:00').toISOString(),
    });
  });

  it('formats preset and custom period labels cleanly', () => {
    const t = (key: Parameters<typeof translate>[1]) => translate('zh-CN', key);
    const nowMs = Date.parse('2026-12-04T12:00:00.000Z');

    expect(formatUsageRangePeriod({ range: '4h', customStart: '', customEnd: '' }, t, 'zh-CN', nowMs))
      .toEqual({ label: '最近 4 小时' });
    expect(formatUsageRangePeriod({ range: 'custom', customStart: '', customEnd: '' }, t, 'zh-CN', nowMs))
      .toEqual({ label: '自定义' });

    const sameDay = formatUsageRangePeriod(
      { range: 'custom', customStart: '2026-12-04T09:15', customEnd: '2026-12-04T18:45' },
      t,
      'zh-CN',
      nowMs,
    );
    expect(sameDay.label).toContain('09:15');
    expect(sameDay.label).toContain('18:45');
    expect(sameDay.title).toContain('2026');

    const startOnly = formatUsageRangePeriod(
      { range: 'custom', customStart: '2026-12-04T09:15', customEnd: '' },
      t,
      'zh-CN',
      nowMs,
    );
    expect(startOnly.label.endsWith('–')).toBe(true);

    const endOnly = formatUsageRangePeriod(
      { range: 'custom', customStart: '', customEnd: '2026-12-04T18:45' },
      t,
      'zh-CN',
      nowMs,
    );
    expect(endOnly.label.startsWith('– ')).toBe(true);

    const midnight = formatUsageRangePeriod(
      { range: 'custom', customStart: '2026-12-04T00:05', customEnd: '2026-12-04T00:45' },
      (key) => translate('en', key),
      'en',
      nowMs,
    );
    expect(midnight.label).toContain('00:05');
    expect(midnight.label).toContain('00:45');
    expect(midnight.label).not.toContain('24:');
  });

  it('notifies subscribers on local writes and cross-tab storage synchronization', async () => {
    const store = createMemoryStorage();
    const prefs = new UsagePreferences(() => store);
    await prefs.initialize({ load: async () => ({}), save: async () => {} });

    const events: Array<string | undefined> = [];
    const unsubscribe = prefs.subscribe((key) => { events.push(key); });

    prefs.setItem(USAGE_RANGE_KEY, '7d');
    expect(events).toEqual([USAGE_RANGE_KEY]);

    // 模拟另一个标签页修改 localStorage 触发 storage 同步
    store.setItem(USAGE_RANGE_KEY, 'today');
    prefs.syncFromStorage(USAGE_RANGE_KEY);
    expect(prefs.getItem(USAGE_RANGE_KEY)).toBe('today');
    expect(events).toEqual([USAGE_RANGE_KEY, USAGE_RANGE_KEY]);

    unsubscribe();
    prefs.setItem(USAGE_RANGE_KEY, 'all');
    expect(events).toEqual([USAGE_RANGE_KEY, USAGE_RANGE_KEY]);
  });

  it('preserves disk-backed preferences when localStorage is cleared while still clearing browser-only stores', async () => {
    const columnsKey = 'cpa-gui.usage-events-visible-cols.v6';
    let disk: Record<string, string> = {
      [columnsKey]: '["time","model"]',
      [USAGE_RANGE_KEY]: '7d',
    };
    const store = createMemoryStorage();
    const backed = new UsagePreferences(() => store);
    await backed.initialize({
      load: async () => ({ ...disk }),
      save: async (values) => { disk = { ...values }; },
    });

    // 模拟外部触发 localStorage.clear() 与 removeItem，不能清空磁盘权威偏好
    backed.syncFromStorage(null);
    backed.syncFromStorage(USAGE_RANGE_KEY);
    expect(backed.getItem(columnsKey)).toBe('["time","model"]');
    expect(backed.getItem(USAGE_RANGE_KEY)).toBe('7d');

    backed.setItem(USAGE_RANGE_KEY, '4h');
    await backed.flush();
    expect(disk).toEqual({
      [columnsKey]: '["time","model"]',
      [USAGE_RANGE_KEY]: '4h',
    });

    // 纯浏览器无后端模式下，localStorage.clear() 应正常清理内存缓存
    const browserOnlyStore = createMemoryStorage({ [USAGE_RANGE_KEY]: '30d' });
    const browserOnly = new UsagePreferences(() => browserOnlyStore);
    browserOnly.setItem(USAGE_RANGE_KEY, '30d');
    browserOnlyStore.clear();
    browserOnly.syncFromStorage(null);
    expect(browserOnly.getItem(USAGE_RANGE_KEY)).toBeNull();
  });
});
