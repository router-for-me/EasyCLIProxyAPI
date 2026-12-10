import { afterEach, beforeEach, describe, expect, it } from 'bun:test';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import {
  countHomeProviderKeys,
  loadHomeOverview,
  loadHomeUsage,
  normalizeHomeModels,
  reconcileHomeModels,
  summarizeHomeCredentials,
  summarizeHomeUsage,
} from '../src/services/homeOverview';
import { usagePreferences } from '../src/services/usagePreferences';
import {
  saveUsageCustomEnd,
  saveUsageCustomStart,
  saveUsageRange,
} from '../src/services/usageRange';

describe('home overview aggregation', () => {
  it('measures success over completed requests and leaves empty/canceled-only windows unmeasured', () => {
    expect(summarizeHomeUsage({ totalRequests: 12, successCount: 9, failureCount: 1, canceledCount: 2 }).successRate).toBe(90);
    expect(summarizeHomeUsage({ totalRequests: 0, successCount: 0, failureCount: 0, canceledCount: 0 }).successRate).toBeNull();
    expect(summarizeHomeUsage({ totalRequests: 5, successCount: 0, failureCount: 0, canceledCount: 5 }).successRate).toBeNull();
    expect(summarizeHomeUsage({ totalRequests: 2, successCount: 0, failureCount: 2, canceledCount: 0 }).successRate).toBe(0);
    expect(() => summarizeHomeUsage({ totalRequests: 0 })).toThrow();
    expect(() => summarizeHomeUsage({ totalRequests: 1, successCount: 2, failureCount: 0, canceledCount: 0 })).toThrow();
  });

  it('deduplicates OAuth files and excludes runtime/API key records', () => {
    expect(summarizeHomeCredentials({ files: [
      { name: 'meta-user.json', source: 'file', status: 'active', cooldowns: [] },
      { name: 'meta-user.json', runtime_only: true, status: 'active' },
      { name: 'codex-user.json', source: 'file', status: 'ready' },
      { name: 'disabled.json', disabled: true },
      { name: 'runtime.json', runtime_only: true, status: 'active' },
      { name: 'key.json', account_type: 'api_key', status: 'active' },
      { name: 'plain-key', status: 'active' },
    ] })).toEqual({ total: 3, available: 2, unavailable: 1, unknown: 0 });
  });

  it('does not call missing, pending, model-only error, or malformed cooldown states available', () => {
    const cooldown = { scope: 'credential', remaining_seconds: 60, retry_at: '2026-10-03T12:00:00Z' };
    expect(summarizeHomeCredentials({ files: [
      { name: 'quota.json', status: 'active', cooldowns: [cooldown] },
      { name: 'expired.json', status: 'error', unavailable: true },
      { name: 'disabled.json', status: 'disabled' },
      { name: 'missing.json' },
      { name: 'pending.json', status: 'pending' },
      { name: 'refreshing.json', status: 'refreshing' },
      { name: 'model-only.json', status: 'error', unavailable: false,
        cooldowns: [{ ...cooldown, scope: 'model', model_key: 'model-a' }] },
      { name: 'unknown-cooldown.json', status: 'active', cooldowns: null },
      { name: 'broken-cooldown.json', status: 'ready', cooldowns: [{}] },
    ] })).toEqual({ total: 9, available: 0, unavailable: 3, unknown: 6 });
    expect(() => summarizeHomeCredentials({})).toThrow();
    expect(() => summarizeHomeCredentials({ files: [null] })).toThrow();
    expect(summarizeHomeCredentials({ files: [] })).toEqual({ total: 0, available: 0, unavailable: 0, unknown: 0 });
  });

  it('counts actual provider keys across groups, including disabled keys and future providers', () => {
    expect(countHomeProviderKeys({
      gemini: [{ name: 'one', keys: [{ 'api-key': 'gemini-1' }, { 'api-key': 'gemini-2', disabled: true }] }],
      'openai-compatibility': [{ name: 'compat', keys: [{ 'api-key': 'compat-1' }, { 'api-key': 'compat-2' }] }],
      meta: [{ keys: [{ 'api-key': 'meta-1' }] }],
      'future-provider': [{ keys: [{ 'api-key': 'next-key' }, { 'api-key': '  ' }, {}] }],
      claude: [{ keys: [] }, { name: 'keyless' }],
    })).toBe(6);
    expect(countHomeProviderKeys({})).toBe(0);
    expect(() => countHomeProviderKeys(['client-key'])).toThrow();
    expect(() => countHomeProviderKeys({ codex: [{ keys: 'invalid' }] })).toThrow();
  });

  it('preserves exposed aliases and case-sensitive model IDs while removing duplicate IDs', () => {
    expect(normalizeHomeModels([
      { name: ' prefix/Model-A ', displayName: 'Model A', isAlias: true },
      { name: 'prefix/Model-A' },
      { name: 'prefix/model-a' },
      { name: 'custom-alias', displayName: '' },
    ])).toEqual([
      { name: 'prefix/Model-A', displayName: 'Model A' },
      { name: 'prefix/model-a' },
      { name: 'custom-alias' },
    ]);
    expect(normalizeHomeModels([])).toEqual([]);
    expect(() => normalizeHomeModels(null)).toThrow();
    expect(() => normalizeHomeModels([{ name: '' }])).toThrow();
  });

  it('reconciles refreshed models while preserving existing display order and reference on reorder-only refreshes', () => {
    const previous = [
      { name: 'model-a', displayName: 'Model A' },
      { name: 'model-b' },
      { name: 'model-c' },
    ];
    const reordered = [
      { name: 'model-c' },
      { name: 'model-a', displayName: 'Model A' },
      { name: 'model-b' },
    ];
    expect(reconcileHomeModels(previous, reordered)).toBe(previous);
    expect(reconcileHomeModels(previous, [
      { name: 'model-d' },
      { name: 'model-c' },
      { name: 'model-a', displayName: 'Model A2' },
    ])).toEqual([
      { name: 'model-a', displayName: 'Model A2' },
      { name: 'model-c' },
      { name: 'model-d' },
    ]);
    expect(reconcileHomeModels(previous, null)).toBeNull();
  });
});

describe('home overview loading', () => {
  let originalWindow: PropertyDescriptor | undefined;
  let originalStorage: PropertyDescriptor | undefined;
  beforeEach(async () => {
    originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
    originalStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
    const values = new Map<string, string>();
    const memoryStorage: Storage = {
      get length() { return values.size; },
      key: (index) => [...values.keys()][index] ?? null,
      getItem: (key) => values.get(key) ?? null,
      setItem: (key, value) => { values.set(key, value); },
      removeItem: (key) => { values.delete(key); },
      clear: () => values.clear(),
    };
    Object.defineProperty(globalThis, 'window', { value: {}, writable: true, configurable: true });
    Object.defineProperty(globalThis, 'localStorage', { configurable: true, get: () => memoryStorage });
    await usagePreferences.initialize({ load: async () => ({}), save: async () => {} });
  });
  afterEach(async () => {
    clearMocks();
    await usagePreferences.flush();
    await usagePreferences.initialize({ load: async () => ({}), save: async () => {} });
    if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
    else Reflect.deleteProperty(globalThis, 'window');
    if (originalStorage) Object.defineProperty(globalThis, 'localStorage', originalStorage);
    else Reflect.deleteProperty(globalThis, 'localStorage');
  });

  const usage = { totalRequests: 5, successCount: 4, failureCount: 1, canceledCount: 0 };

  it('loads a rolling 24 hour window locally without contacting a stopped core', async () => {
    const calls: string[] = [];
    mockIPC((command, args) => {
      calls.push(command);
      expect(command).toBe('get_usage_overview');
      expect(args?.query).toEqual({ start: '2026-10-02T08:30:00.000Z', end: '2026-10-03T08:30:00.000Z' });
      return usage;
    });
    expect(await loadHomeOverview(false, Date.parse('2026-10-03T08:30:00Z'))).toEqual({
      usage: { ...usage, successRate: 80 }, credentials: null, providerKeys: null, models: null, errors: {},
    });
    expect(calls).toEqual(['get_usage_overview']);
  });

  it('follows the saved usage records range preference including all-time and custom bounds', async () => {
    const nowMs = Date.parse('2026-10-03T08:30:00Z');
    const queries: Array<unknown> = [];
    mockIPC((command, args) => {
      expect(command).toBe('get_usage_overview');
      queries.push(args?.query);
      return usage;
    });

    saveUsageRange('4h');
    await loadHomeOverview(false, nowMs);
    expect(queries.at(-1)).toEqual({
      start: '2026-10-03T04:30:00.000Z',
      end: '2026-10-03T08:30:00.000Z',
    });

    saveUsageRange('7d');
    await loadHomeUsage(nowMs);
    expect(queries.at(-1)).toEqual({
      start: '2026-09-26T08:30:00.000Z',
      end: '2026-10-03T08:30:00.000Z',
    });

    saveUsageRange('today');
    await loadHomeUsage(nowMs);
    const localNow = new Date(nowMs);
    const expectedTodayStart = new Date(
      localNow.getFullYear(),
      localNow.getMonth(),
      localNow.getDate(),
    ).toISOString();
    expect(queries.at(-1)).toEqual({
      start: expectedTodayStart,
      end: '2026-10-03T08:30:00.000Z',
    });

    saveUsageRange('all');
    await loadHomeOverview(false, nowMs);
    expect(queries.at(-1)).toEqual({});

    saveUsageRange('custom');
    saveUsageCustomStart('2026-10-01T10:00');
    saveUsageCustomEnd('2026-10-02T18:30');
    await loadHomeOverview(false, nowMs);
    expect(queries.at(-1)).toEqual({
      start: new Date('2026-10-01T10:00').toISOString(),
      end: new Date('2026-10-02T18:30').toISOString(),
    });
  });

  it('keeps enabled API and OAuth models in the overview after the routable list shrinks', async () => {
    const requests: string[] = [];
    let available = [{ name: 'exposed-alias' }, { name: 'team/api-alias' }, { name: 'oauth-model' }];
    mockIPC((command, args) => {
      if (command === 'get_usage_overview') return usage;
      if (command === 'get_core_models') return available;
      expect(command).toBe('management_request');
      const request = args?.request as { method: string; path: string; query?: { name: string } };
      expect(request.method).toBe('GET');
      requests.push(request.path);
      if (request.path === '/credentials') return { files: [
        { name: 'muse.json', status: 'error', unavailable: true },
        { name: 'disabled.json', status: 'disabled' },
      ] };
      if (request.path === '/credentials/models') {
        expect(request.query).toEqual({ name: 'muse.json' });
        return { models: [{ id: 'oauth-model' }, { id: 'exposed-alias' }] };
      }
      if (request.path === '/config/routing/force-model-prefix') return true;
      if (request.path === '/config/api-keys') return {
        codex: [{
          prefix: 'team',
          models: [{ name: 'group-model' }],
          'excluded-models': ['*'],
          keys: [
            { 'api-key': 'provider-key', models: [
              { name: 'upstream-name', alias: 'api-alias' },
              { name: 'blocked-upstream', alias: 'blocked-alias' },
            ], 'excluded-models': ['blocked-*'] },
            { 'api-key': 'disabled-key', disabled: true, models: [{ name: 'disabled-model' }] },
          ],
        }],
        'openai-compatibility': [{ disabled: true, models: [{ name: 'disabled-group-model' }], keys: [] }],
      };
      throw new Error(`Unexpected path ${request.path}`);
    });
    const beforeCooling = await loadHomeOverview(true);
    expect(beforeCooling).toEqual({
      usage: { ...usage, successRate: 80 }, credentials: { total: 2, available: 0, unavailable: 2, unknown: 0 },
      providerKeys: 2, models: available, errors: {},
    });
    expect(requests.sort()).toEqual([
      '/config/api-keys', '/config/routing/force-model-prefix', '/credentials', '/credentials/models',
    ]);

    available = [{ name: 'exposed-alias' }];
    expect((await loadHomeOverview(true)).models).toEqual(beforeCooling.models);
  });

  it('treats an omitted force-model-prefix config node as false and strips redundant display names', async () => {
    mockIPC((command, args) => {
      if (command === 'get_usage_overview') return usage;
      if (command === 'get_core_models') return [];
      const request = args?.request as { path: string };
      if (request.path === '/credentials') return { files: [{ name: 'muse.json', status: 'error', unavailable: true }] };
      if (request.path === '/credentials/models') {
        return { models: [
          { id: 'oauth-model', display_name: 'oauth-model' },
          { id: 'titled-model', display_name: 'Titled Model' },
        ] };
      }
      if (request.path === '/config/routing/force-model-prefix') {
        throw new Error('Management API error (404): not_found');
      }
      if (request.path === '/config/api-keys') return {
        codex: [{
          prefix: 'team',
          keys: [{ 'api-key': 'provider-key', models: [{ name: 'api-model', 'display-name': 'api-model' }] }],
        }],
      };
      throw new Error(`Unexpected path ${request.path}`);
    });

    expect((await loadHomeOverview(true)).models).toEqual([
      { name: 'api-model' },
      { name: 'team/api-model', displayName: 'api-model' },
      { name: 'oauth-model' },
      { name: 'titled-model', displayName: 'Titled Model' },
    ]);
  });

  it('keeps successful metrics when independent requests fail and reports failed values as unknown', async () => {
    mockIPC((command, args) => {
      if (command === 'get_usage_overview') return usage;
      if (command === 'get_core_models') throw 'Model list unavailable';
      const request = args?.request as { path: string };
      if (request.path === '/credentials') return { files: [] };
      throw new Error('Management API error (401): unauthorized');
    });
    expect(await loadHomeOverview(true)).toEqual({
      usage: { ...usage, successRate: 80 }, credentials: { total: 0, available: 0, unavailable: 0, unknown: 0 },
      providerKeys: null, models: null,
      errors: { providerKeys: 'Management API error (401): unauthorized', models: 'Model list unavailable' },
    });
  });

  it('treats only an explicitly absent provider config node as an empty configuration', async () => {
    for (const message of ['Management API error (404): not_found', 'Management API error (404): 404 page not found']) {
      mockIPC((command, args) => {
        if (command === 'get_usage_overview') throw new Error('Usage database unavailable');
        if (command === 'get_core_models') return [];
        const request = args?.request as { path: string };
        if (request.path === '/credentials') return { files: [] };
        throw message;
      });
      const overview = await loadHomeOverview(true);
      expect(overview.usage).toBeNull();
      expect(overview.errors.usage).toBe('Usage database unavailable');
      expect(overview.models).toEqual([]);
      if (message.endsWith(': not_found')) {
        expect(overview.providerKeys).toBe(0);
        expect(overview.errors.providerKeys).toBeUndefined();
      } else {
        expect(overview.providerKeys).toBeNull();
        expect(overview.errors.providerKeys).toBe(message);
      }
    }
  });
});
