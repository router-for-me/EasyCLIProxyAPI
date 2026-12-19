import { afterEach, beforeEach, describe, expect, it } from 'bun:test';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import {
  buildQuotaWindowRanges, clearCredentialWindowUsageCache, inferQuotaWindowDefinition,
  loadCredentialQuotaWindowUsage, matchesModelScope,
} from '../src/services/credentialWindowUsage';
import { quotaRowsFor, type QuotaProvider } from '../src/services/quotaService';
import { parsePluginCredentialQuota } from '../src/services/pluginCredentialQuota';
import { filterMockUsage } from '../src/mocks/usageMock';
import type { UsageQuery, UsageRecord } from '../src/services/usage';

const nowMs = Date.parse('2026-12-19T10:31:00Z');
const definitions = (provider: QuotaProvider, payload: unknown) =>
  quotaRowsFor(provider, payload).map((row, i) => inferQuotaWindowDefinition(row, i, provider, nowMs));

describe('credential quota attribution', () => {
  it('preserves provider durations independently of the localized label', () => {
    const codex = definitions('codex', { rate_limit: { primary_window: { limit_window_seconds: 31 * 86400 } } });
    expect(codex[0].durationSeconds).toBe(31 * 86400);
    expect(definitions('kimi', { limits: [{ name: 'Pro', window: { duration: 90, timeUnit: 'SECOND' }, limit: 50 }] })[0].durationSeconds).toBe(90);
    expect(definitions('meta', { subs_usage: { window: { window_duration_mins: 90, used_percent: 15 } } })[0].durationSeconds).toBe(5400);
    expect(definitions('zai', { limits: [{ type: 'TOKENS_LIMIT', unit: 3, number: 3, percentage: 12 }] })[0].durationSeconds).toBe(10800);
    expect(definitions('devin', { userStatus: { planStatus: { dailyQuotaRemainingPercent: 60, weeklyQuotaRemainingPercent: 80 } } })
      .map(d => d.durationSeconds)).toEqual([86400, 604800]);
    const [monthly] = definitions('xai', { monthlyLimit: 1000, used: 100, billingPeriodStart: '2026-12-01T00:00:00Z', billingPeriodEnd: '2027-01-01T00:00:00Z' });
    expect(monthly.cycleStartMs).toBe(Date.parse('2026-12-01T00:00:00Z'));
  });

  it('does not charge all traffic to feature-only or non-time meters', () => {
    const rate = { primary_window: { used_percent: 1 } };
    expect(definitions('codex', { rate_limit: rate, code_review_rate_limit: rate, additional_rate_limits: [{ rate_limit: rate }] })
      .map(d => d.windowMode)).toEqual(['rolling', 'non_window', 'non_window']);
    const [opus, cowork, fable, extra] = definitions('claude', {
      seven_day_opus: { utilization: 10 }, seven_day_cowork: { utilization: 20 },
      iguana_necktie: { utilization: 25 }, extra_usage: { is_enabled: true, utilization: 40 },
    });
    expect(matchesModelScope('claude-opus-5', opus.modelScope)).toBe(true);
    expect(matchesModelScope('claude-opus-5', fable.modelScope)).toBe(false);
    expect(matchesModelScope('claude-fable-5', fable.modelScope)).toBe(true);
    expect([cowork.windowMode, extra.windowMode]).toEqual(['non_window', 'non_window']);
    expect(definitions('copilot', { quota_snapshots: { premium_interactions: { percent_remaining: 50 } } })[0].windowMode).toBe('non_window');
    const plugin = parsePluginCredentialQuota({ summary: [{ label: 'Weekly balance', value: 10 }] });
    expect(inferQuotaWindowDefinition(plugin.rows[0], 0, 'plugin', nowMs).windowMode).toBe('non_window');
  });

  it('drops pre-reset spend and stale percentage immediately at rollover', () => {
    const row = { label: '5h', remainingPercent: 1, resetAtMs: nowMs };
    const def = inferQuotaWindowDefinition(row, 0, 'codex', nowMs);
    expect(buildQuotaWindowRanges(def, nowMs).current).toBeNull();
    expect(def.usedPercent).toBeNull();
    expect(buildQuotaWindowRanges(def, nowMs + 2000).current).toEqual({ fromMs: nowMs, toMs: nowMs + 2000 });
  });
});

describe('usage queries', () => {
  let original: PropertyDescriptor | undefined;
  beforeEach(() => {
    original = Object.getOwnPropertyDescriptor(globalThis, 'window');
    Object.defineProperty(globalThis, 'window', { value: {}, configurable: true, writable: true });
    clearCredentialWindowUsageCache();
  });
  afterEach(() => {
    clearMocks();
    clearCredentialWindowUsageCache();
    if (original) Object.defineProperty(globalThis, 'window', original);
    else Reflect.deleteProperty(globalThis, 'window');
  });

  it('attributes both screenshot requests to each Codex window, once per credential', async () => {
    const events = [
      ['a', 23, 13600, 153100, 1.239608], ['a', 42, 11900, 154300, 0.089415],
      ['b', 42, 11900, 999, 7], ['a', 15, 1000, 3, 0.5],
    ].map(([auth_index, sec, latency_ms, total_tokens, total]) => ({
      auth_index, timestamp: `2026-12-19T10:30:${sec}Z`, latency_ms, tokens: { total_tokens }, cost: { total },
    })) as UsageRecord[];
    mockIPC((_, args) => {
      const rows = filterMockUsage(events, args?.query as UsageQuery);
      return { totalRequests: rows.length, successCount: rows.length, failureCount: 0, pricedRequests: rows.length,
        totalTokens: rows.reduce((sum, r) => sum + r.tokens.total_tokens, 0),
        estimatedCost: rows.reduce((sum, r) => sum + r.cost!.total, 0) };
    });
    const rows = [18000, 604800].map(durationSeconds => ({ label: 'Window', durationSeconds, remainingPercent: 92,
      resetAtMs: nowMs - 30000 + durationSeconds * 1000 }));
    const load = (auth_index: string, provider: string, time = nowMs) => loadCredentialQuotaWindowUsage(
      { auth_index, provider }, { status: 'success', rows }, { nowMs: time, includePrevious: true });
    for (const entry of (await load('a', 'codex')).values()) {
      expect(entry.current?.totalTokens).toBe(307400);
      expect(entry.current?.estimatedCost).toBeCloseTo(1.329023, 6);
      expect(entry.previous?.totalTokens).toBe(3);
    }
    expect((await load('b', 'codex')).get(0)?.current?.estimatedCost).toBe(7);
    expect((await load('a', 'codex', nowMs - 10000)).get(0)?.current?.totalTokens).toBe(153100);
    rows[0].resetAtMs -= 7000;
    const boundary = (await load('a', 'claude')).get(0)!;
    expect(boundary.current?.totalTokens).toBe(307400);
    expect(boundary.previous?.totalTokens).toBe(3);
  });

  it('splits Argon out of Gemini and includes both Claude and GPT in their shared group', async () => {
    const models = ['gemini-4-argon', 'gemini-4-carbon', 'claude-opus-5', 'gpt-6.3-astra'];
    mockIPC(() => ({ rows: models.map((model, i) => ({ model, requests: 1, totalTokens: 10, estimatedCost: 2 ** i, price: {} })) }));
    const rows = quotaRowsFor('antigravity', { groups: ['Gemini Models', 'Gemini 4 Argon', 'Claude and GPT Models']
      .map(displayName => ({ displayName, buckets: [{ window: '5h', remainingFraction: 0.9 }] })) });
    const entries = await loadCredentialQuotaWindowUsage({ auth_index: 'test', provider: 'antigravity' }, { status: 'success', rows }, { nowMs });
    expect([...entries.values()].map(e => e.current?.estimatedCost)).toEqual([2, 1, 12]);
    expect(entries.get(2)?.current?.successRate).toBeNull();
  });
});
