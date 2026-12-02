import { describe, expect, it } from 'bun:test';
import { applyCodexObservations, mergeCodexObservations, type CodexObservedQuota } from '../src/services/codexObservedQuota';
import { idleQuota, quotaRowsFor, type AuthFile, type QuotaState } from '../src/services/quotaService';

const t1 = '2026-08-21T08:00:00Z';
const t2 = '2026-08-21T09:00:00Z';
const t3 = '2026-08-21T10:00:00Z';
const t4 = '2026-08-21T11:00:00Z';
const ms = (value: string) => Date.parse(value);
const file = (signals: Record<string, unknown>, observedAt = t1, extra: AuthFile = {}): AuthFile => ({
  provider: 'codex', quota: { signals, observed_at: observedAt }, ...extra,
});
const primary = (percent: unknown) => ({ 'X-Codex-Primary-Used-Percent': percent });
const secondary = (percent: unknown) => ({ 'X-Codex-Secondary-Used-Percent': percent });
const merge = (current: CodexObservedQuota | undefined, signals: Record<string, unknown>, time: string) =>
  mergeCodexObservations(current, file(signals, time));

const mainRow = (quota: QuotaState, kind: 'primary' | 'secondary') =>
  quota.rows.find((row) => row.codexWindow === kind);

describe('passive Codex quota observations', () => {
  it('reads actual core credential payloads, using case-insensitive named main headers', () => {
    const observed = mergeCodexObservations(undefined, file({
      'X-Codex-Plan-Type': 'pro',
      'X-Codex-Primary-Used-Percent': '51',
      'x-CoDeX-PRimARy-Window-Minutes': '10080',
      'X-Codex-Primary-Reset-At': '1787588999',
      'x-codex-secondary-used-percent': '25.5',
      'X-Codex-Secondary-Window-Minutes': '300',
      'X-Codex-Secondary-Reset-At': '1787588998',
      'X-Codex-Bengalfox-Primary-Used-Percent': '99',
      'X-Codex-Additional-Spark-Secondary-Used-Percent': '100',
      'X-Codex-Credits-Balance': '500',
    }));
    const quota = applyCodexObservations(idleQuota(), observed);
    const expectedRows = quotaRowsFor('codex', { rate_limit: {
      primary_window: { used_percent: 51, limit_window_seconds: 604_800, reset_at: 1787588999 },
      secondary_window: { used_percent: 25.5, limit_window_seconds: 18_000, reset_at: 1787588998 },
    } });
    expect(quota).toMatchObject({ status: 'success', fetchedAt: ms(t1), rows: expectedRows });
    expect(quota.rows.map((row) => row.codexWindow)).toEqual(['secondary', 'primary']);
    expect(quota.rows.map((row) => row.remainingPercent)).toEqual([74.5, 49]);
    expect(quota.creditBalance).toBeUndefined();
  });

  it('preserves each window and its metadata through sparse responses, and advances only real percentages', () => {
    const first = merge(undefined, {
      ...primary('10'), 'X-Codex-Primary-Window-Minutes': '300', 'X-Codex-Primary-Reset-At': '1787588999',
      ...secondary('20'), 'X-Codex-Secondary-Window-Minutes': '10080', 'X-Codex-Secondary-Reset-At': '1787999999',
    }, t1)!;
    const second = merge(first, primary('30'), t2)!;
    const quota = applyCodexObservations(idleQuota(), second);
    expect(mainRow(quota, 'primary')).toMatchObject({ remainingPercent: 70, resetAtMs: 1787588999000 });
    expect(mainRow(quota, 'secondary')).toMatchObject({ remainingPercent: 80, resetAtMs: 1787999999000 });
    expect(quota.fetchedAt).toBe(ms(t2));
    const unrelated = merge(second, {
      'X-Codex-Credits-Balance': '4',
      'X-Codex-Limit-Reached': 'true',
      'Retry-After': '60',
      'X-Codex-Secondary-Window-Minutes': '300',
    }, t3);
    expect(unrelated).toBe(second);
    expect(merge(second, primary('30'), t1)).toBe(second);
    expect(merge(second, primary('30'), t2)).toBe(second);
    const repeatedButFresh = merge(second, primary('30'), t3)!;
    expect(repeatedButFresh).not.toBe(second);
    expect(applyCodexObservations(idleQuota(), repeatedButFresh).fetchedAt).toBe(ms(t3));
    expect(repeatedButFresh.secondary).toBe(first.secondary);
  });

  it('recovers sparse window snapshots from model_quotas without treating additional limits as main windows', () => {
    const observed = mergeCodexObservations(undefined, file({ ...primary('44') }, t3, {
      model_quotas: {
        'gpt-a': { observed_at: t1, signals: { ...primary('10'), 'X-Codex-Primary-Window-Minutes': '300' } },
        'gpt-b': { observed_at: t2, signals: { ...secondary('20'), 'X-Codex-Secondary-Window-Minutes': '10080' } },
        spark: { observed_at: t4, signals: { 'X-Codex-Bengalfox-Primary-Used-Percent': '99' } },
      },
    }))!;
    const quota = applyCodexObservations(idleQuota(), observed);
    expect(mainRow(quota, 'primary')?.remainingPercent).toBe(56);
    expect(mainRow(quota, 'secondary')?.remainingPercent).toBe(80);
    expect(quota.fetchedAt).toBe(ms(t3));
    expect(observed.primary?.windowMinutes?.value).toBe(300);
    expect(observed.secondary?.observedAtMs).toBe(ms(t2));
  });

  it('fills older missing metadata without rolling back a newer percentage', () => {
    const first = merge(undefined, primary('60'), t3)!;
    const filled = merge(first, {
      ...primary('40'), 'X-Codex-Primary-Window-Minutes': '300', 'X-Codex-Primary-Reset-At': '1787588999',
    }, t1)!;
    const quota = applyCodexObservations(idleQuota(), filled);
    expect(mainRow(quota, 'primary')).toMatchObject({ remainingPercent: 40, resetAtMs: 1787588999000 });
    expect(filled.primary?.windowMinutes?.observedAtMs).toBe(ms(t1));
    expect(quota.fetchedAt).toBe(ms(t3));
  });

  it('merges missing metadata at the same timestamp only for an identical percentage', () => {
    const first = mergeCodexObservations(undefined, file(primary('20'), t1, {
      model_quotas: { model: { observed_at: t1, signals: {
        ...primary('20'), 'X-Codex-Primary-Window-Minutes': '300', 'X-Codex-Primary-Reset-At': '1787588999',
      } } },
    }))!;
    expect(first.primary?.windowMinutes?.value).toBe(300);
    expect(first.primary?.resetAtMs?.value).toBe(1787588999000);
    expect(merge(first, { ...primary('20'), 'X-Codex-Primary-Window-Minutes': '300' }, t1)).toBe(first);
    expect(merge(first, { ...primary('30'), 'X-Codex-Primary-Window-Minutes': '400' }, t1)).toBe(first);
  });

  it('rejects out-of-order observations per window, including sub-millisecond Go timestamps', () => {
    const first = merge(undefined, { ...primary('20'), ...secondary('10') }, '2026-08-21T08:00:00.000000100Z')!;
    const newer = merge(first, primary('40'), '2026-08-21T08:00:00.000000300Z')!;
    const older = merge(newer, { ...primary('30'), ...secondary('50') }, '2026-08-21T08:00:00.000000200Z')!;
    const quota = applyCodexObservations(idleQuota(), older);
    expect(mainRow(quota, 'primary')?.remainingPercent).toBe(60);
    expect(mainRow(quota, 'secondary')?.remainingPercent).toBe(50);
    expect(merge(older, primary('1'), '2026-08-21T10:00:00.000000299+02:00')).toBe(older);
  });

  it('requires valid ISO observation times and strictly valid percentages', () => {
    for (const invalidTime of ['', '1787279282000', '2026-08-21', '2026-08-21T08:00:00',
      '2026-02-30T08:00:00Z', '2026-13-01T08:00:00Z', '2026-08-21T25:00:00Z',
      '2026-08-21T08:00:00+25:00', '2026-08-21T08:00:00.1234567890Z']) {
      expect(mergeCodexObservations(undefined, file(primary('10'), invalidTime))).toBeUndefined();
    }
    for (const invalid of [undefined, null, false, [], [10], {}, '', ' ', '0x10', '10%', 'Infinity',
      NaN, Infinity, -0.1, 100.01, '-1', '101']) {
      expect(mergeCodexObservations(undefined, file(primary(invalid)))).toBeUndefined();
    }
    for (const value of ['0', '100', 0, 100, '0.5']) {
      expect(mergeCodexObservations(undefined, file(primary(value)))).toBeDefined();
    }
    expect(mergeCodexObservations(undefined, file({
      'X-Codex-Primary-Used-Percent': '10', 'x-codex-primary-used-percent': '20',
    }))).toBeUndefined();
  });

  it('uses only valid optional metadata and anchors reset-after-seconds to the observation', () => {
    const observed = mergeCodexObservations(undefined, file({
      ...primary('10'), 'X-Codex-Primary-Window-Minutes': false,
      'X-Codex-Primary-Reset-At': '0', 'X-Codex-Primary-Reset-After-Seconds': '3600',
      ...secondary('50'), 'X-Codex-Secondary-Window-Minutes': '0',
      'X-Codex-Secondary-Reset-At': '-1', 'X-Codex-Secondary-Reset-After-Seconds': '-1',
    }))!;
    const quota = applyCodexObservations(idleQuota(), observed);
    expect(mainRow(quota, 'primary')?.resetAtMs).toBe(ms(t1) + 3_600_000);
    expect(mainRow(quota, 'secondary')?.resetAtMs).toBeUndefined();
    expect(observed.primary?.windowMinutes).toBeUndefined();
    expect(observed.secondary?.windowMinutes).toBeUndefined();
  });

  it('lets a newer manual snapshot win per window, preserving metadata and extra limits', () => {
    const manualRows = quotaRowsFor('codex', {
      rate_limit: {
        primary_window: { used_percent: 60, limit_window_seconds: 36_000, reset_at: 1787600000 },
        secondary_window: { used_percent: 70, limit_window_seconds: 604_800, reset_at: 1788000000 },
      },
      code_review_rate_limit: { primary_window: { used_percent: 11, limit_window_seconds: 18_000 } },
      additional_rate_limits: [{ limit_name: 'Spark', rate_limit: { primary_window: { used_percent: 12 } } }],
      spend_control: { individual_limit: { used_percent: 13 } },
    });
    const manual: QuotaState = {
      status: 'success', rows: manualRows, fetchedAt: ms(t2), plan: 'team', creditBalance: '12',
      creditsUnlimited: false, resetCredits: 2, resetCreditExpiries: ['2027-01-01T00:00:00Z'],
    };
    const old = merge(undefined, {
      ...primary('10'), 'X-Codex-Primary-Window-Minutes': '300', 'X-Codex-Primary-Reset-At': '1787588999',
      ...secondary('20'), 'X-Codex-Secondary-Reset-At': '1787999999',
    }, t1)!;
    expect(applyCodexObservations(manual, old)).toBe(manual);
    const later = merge(old, primary('25'), t3)!;
    const display = applyCodexObservations(manual, later);
    expect(display).not.toBe(manual);
    expect(display.fetchedAt).toBe(ms(t3));
    expect(mainRow(display, 'primary')).toEqual({ ...mainRow(manual, 'primary')!, remainingPercent: 75 });
    expect(mainRow(display, 'secondary')).toBe(mainRow(manual, 'secondary'));
    expect(display.rows.slice(2)).toEqual(manualRows.slice(2));
    expect(display).toMatchObject({ plan: 'team', creditBalance: '12', creditsUnlimited: false, resetCredits: 2,
      resetCreditExpiries: ['2027-01-01T00:00:00Z'] });
    expect(manual.rows).toBe(manualRows);
    expect(mainRow(manual, 'primary')?.remainingPercent).toBe(40);
    expect(applyCodexObservations({ ...manual, fetchedAt: ms(t3) }, later).rows).toBe(manual.rows);
  });

  it('inserts a newly observed window without modifying similarly named extra-limit rows', () => {
    const rows = quotaRowsFor('codex', {
      rate_limit: { primary_window: { used_percent: 10 } },
      additional_rate_limits: [{ limit_name: 'Spark', rate_limit: { secondary_window: { used_percent: 99 } } }],
    });
    const manual: QuotaState = { status: 'success', rows, fetchedAt: ms(t1) };
    const observed = merge(undefined, secondary('30'), t2)!;
    const display = applyCodexObservations(manual, observed);
    expect(display.rows.map((row) => row.codexWindow)).toEqual(['primary', 'secondary', undefined]);
    expect(mainRow(display, 'secondary')?.remainingPercent).toBe(70);
    expect(display.rows[0]).toBe(rows[0]);
    expect(display.rows[2]).toBe(rows[1]);
  });

  it('does not hide loading or a newer/unorderable explicit error', () => {
    const observed = merge(undefined, primary('10'), t2)!;
    const loading: QuotaState = { status: 'loading', rows: [], pendingAction: 'reset' };
    const error: QuotaState = { status: 'error', rows: [], error: 'failed', errorStatus: 403, failedAtMs: ms(t3) };
    expect(applyCodexObservations(loading, observed)).toBe(loading);
    expect(applyCodexObservations(error, observed)).toBe(error);
    const unknownTime = { ...error, failedAtMs: undefined };
    expect(applyCodexObservations(unknownTime, observed)).toBe(unknownTime);
    const oldError = { ...error, failedAtMs: ms(t1) };
    expect(applyCodexObservations(oldError, observed)).toMatchObject({
      status: 'success', error: undefined, errorStatus: undefined, failedAtMs: undefined, fetchedAt: ms(t2),
      rows: [{ remainingPercent: 90 }],
    });
  });

  it('ignores missing, malformed and non-Codex payloads and never uses list/request times', () => {
    const observed = merge(undefined, primary('10'), t1)!;
    for (const other of [
      { provider: 'claude', quota: { signals: primary('80'), observed_at: t3 } },
      { provider: 'xai', quota: { signals: primary('80'), observed_at: t3 } },
      { provider: 'unknown', quota: { signals: primary('80'), observed_at: t3 } },
    ]) {
      expect(mergeCodexObservations(undefined, other)).toBeUndefined();
      expect(mergeCodexObservations(observed, other)).toBeUndefined();
    }
    for (const bad of [
      { provider: 'codex' },
      { provider: 'codex', observed_at: t3, quota: { signals: primary('80') } },
      { provider: 'codex', quota: { observed_at: t3, signals: null }, model_quotas: [] },
      { provider: 'codex', quota: { observed_at: t3, signals: { 'Retry-After': '10' } }, cooldowns: [{ expires_at: t4 }] },
    ]) {
      expect(mergeCodexObservations(observed, bad)).toBe(observed);
    }
    const idle = idleQuota();
    expect(applyCodexObservations(idle, undefined)).toBe(idle);
  });
});
