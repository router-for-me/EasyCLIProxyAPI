import { afterEach, beforeEach, describe, expect, it } from 'bun:test';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { canResetCodexQuota, resetCodexQuotaWithConfirmation } from '../src/services/quotaActions';
import { getQuotaCacheSnapshot, pruneQuotaCache, updateQuotaCache } from '../src/services/quotaCache';
import { quotaKey, type QuotaState } from '../src/services/quotaService';

const file = { name: 'confirm-test.json', provider: 'codex', auth_index: 'confirm-test' };
const key = quotaKey(file);
const credit = { id: 'first', expiresAt: '2030-01-01T00:00:00Z' };
const previous: QuotaState = {
  resetCreditItems: [credit, { id: 'second', expiresAt: '2030-02-01T00:00:00Z' }],
  status: 'success', rows: [{ label: '5h', remainingPercent: 0 }], resetCredits: 2, resetCreditsApplicable: 1,
};
let originalWindow: PropertyDescriptor | undefined;
let originalCache: ReturnType<typeof getQuotaCacheSnapshot>;
let upstreamCalls: { url: string; method: string }[];
let consumeError: boolean;
let refreshError: boolean;
let creditRefreshError: boolean;
let cooldownIndex: string;
let consumed: string;

beforeEach(() => {
  originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  Object.defineProperty(globalThis, 'window', { value: {}, writable: true, configurable: true });
  originalCache = getQuotaCacheSnapshot();
  updateQuotaCache({ [key]: previous });
  upstreamCalls = [];
  consumeError = false;
  refreshError = false;
  creditRefreshError = false;
  cooldownIndex = file.auth_index;
  consumed = '';
  mockIPC((command, payload) => {
    if (command !== 'management_request') throw new Error('Unexpected IPC command: ' + command);
    const request = (payload as { request: { path: string; body: { url: string; method: string; data?: string } } }).request;
    if (request.path === '/routing/cooldown/reset') return { status: 'ok', auth_index: cooldownIndex };
    expect(request.path).toBe('/requests/api-call');
    upstreamCalls.push(request.body);
    if (request.body.url.endsWith('/consume') && consumeError) return { status_code: 409, body: 'reset denied' };
    if (creditRefreshError && consumed && request.body.url.endsWith('/rate-limit-reset-credits')) {
      return { status_code: 503, body: 'credits unavailable' };
    }
    if (request.body.url.endsWith('/usage') && refreshError) return { status_code: 503, body: 'usage unavailable' };
    if (request.body.url.endsWith('/consume')) consumed = JSON.parse(request.body.data!).credit_id;
    const cards = previous.resetCreditItems!.filter(card => card.id !== consumed);
    return {
      status_code: 200,
      body: request.body.url.endsWith('/usage')
        ? { rate_limit: { primary_window: { used_percent: 0 } } }
        : request.body.url.endsWith('/consume') ? { code: 'reset' }
        : { available_count: cards.length, credits: cards.map(card => ({ ...card, status: 'available', reset_type: 'codex_rate_limits' })) },
    };
  });
});

afterEach(() => {
  clearMocks();
  if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
  else Reflect.deleteProperty(globalThis, 'window');
  updateQuotaCache(originalCache);
});

describe('quota action confirmation with fully mocked IPC', () => {
  it('preserves displayed quota and sends nothing until explicit confirmation', async () => {
    let decide!: (confirmed: boolean) => void;
    const resetting = resetCodexQuotaWithConfirmation(file, () => new Promise((resolve) => { decide = resolve; }));
    expect(getQuotaCacheSnapshot()[key]).toBe(previous);
    expect(upstreamCalls).toHaveLength(0);
    decide(true);
    expect(await resetting).toBe('success');
    expect(upstreamCalls.filter((request) => request.url.endsWith('/consume'))).toHaveLength(1);
    expect(upstreamCalls[0].url.endsWith('/rate-limit-reset-credits')).toBe(true);
    expect(upstreamCalls[1].method).toBe('POST');
    expect(getQuotaCacheSnapshot()[key]).toMatchObject({ status: 'success', resetCredits: 1, actionResult: { action: 'reset', status: 'success' } });
  });

  it('redeems only the manually selected card and refreshes the remaining list', async () => {
    expect(await resetCodexQuotaWithConfirmation(file, async picker => {
      expect(picker!.cards.map(card => card.id)).toEqual(['first', 'second']);
      picker!.select('second');
      return true;
    })).toBe('success');
    expect(consumed).toBe('second');
    expect(getQuotaCacheSnapshot()[key].resetCreditItems?.map(card => card.id)).toEqual(['first']);
  });

  it('blocks another redemption if cooldown acknowledgement belongs to another credential', async () => {
    cooldownIndex = 'wrong';
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('cooldown-error');
    expect(consumed).toBe('first');
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('cancelled');
    expect(upstreamCalls.filter(call => call.url.endsWith('/consume'))).toHaveLength(1);
  });

  it.each([false, null, undefined, 'unexpected', 'true'])('never consumes on cancellation or an invalid answer: %s', async (answer) => {
    expect(await resetCodexQuotaWithConfirmation(file, async () => answer as boolean)).toBe('cancelled');
    expect(upstreamCalls).toHaveLength(0);
    expect(getQuotaCacheSnapshot()[key]).toBe(previous);
  });

  it('releases the reservation if opening the confirmation fails', async () => {
    await expect(resetCodexQuotaWithConfirmation(file, async () => { throw new Error('confirmation unavailable'); }))
      .rejects.toThrow('confirmation unavailable');
    expect(getQuotaCacheSnapshot()[key]).toBe(previous);
    expect(upstreamCalls).toHaveLength(0);
    await resetCodexQuotaWithConfirmation(file, async () => true);
    expect(upstreamCalls.filter((request) => request.url.endsWith('/consume'))).toHaveLength(1);
  });

  it('reserves the account while awaiting a decision and prevents duplicate confirmations', async () => {
    let decide!: (confirmed: boolean) => void;
    let confirmations = 0;
    const ask = () => { confirmations++; return new Promise<boolean>((resolve) => { decide = resolve; }); };
    const first = resetCodexQuotaWithConfirmation(file, ask);
    expect(await resetCodexQuotaWithConfirmation(file, ask)).toBe('cancelled');
    expect(confirmations).toBe(1);
    expect(upstreamCalls).toHaveLength(0);
    decide(true);
    await first;
    expect(upstreamCalls.filter((request) => request.url.endsWith('/consume'))).toHaveLength(1);
  });

  it('ignores approval after the credential is removed', async () => {
    let decide!: (confirmed: boolean) => void;
    const resetting = resetCodexQuotaWithConfirmation(file, () => new Promise((resolve) => { decide = resolve; }));
    pruneQuotaCache(new Set());
    decide(true);
    expect(await resetting).toBe('cancelled');
    expect(upstreamCalls).toHaveLength(0);
    expect(getQuotaCacheSnapshot()[key]).toBeUndefined();
  });

  it('does not act on a stale quota snapshot or overwrite newer data', async () => {
    let decide!: (confirmed: boolean) => void;
    const resetting = resetCodexQuotaWithConfirmation(file, () => new Promise((resolve) => { decide = resolve; }));
    const newer: QuotaState = { status: 'success', rows: [], resetCredits: 3 };
    updateQuotaCache({ [key]: newer });
    decide(true);
    await resetting;
    expect(getQuotaCacheSnapshot()[key]).toBe(newer);
    expect(upstreamCalls).toHaveLength(0);
  });

  it.each([0, undefined])('allows a confirmed reset with full quota regardless of applicable credits: %s', async (applicable) => {
    const quota: QuotaState = {
      ...previous, rows: [{ label: '5h', remainingPercent: 100 }], resetCreditsApplicable: applicable,
    };
    updateQuotaCache({ [key]: quota });
    expect(canResetCodexQuota(file, quota)).toBe(true);
    expect(await resetCodexQuotaWithConfirmation(file, async () => false)).toBe('cancelled');
    expect(upstreamCalls).toHaveLength(0);
    expect(getQuotaCacheSnapshot()[key]).toBe(quota);

    let decide!: (confirmed: boolean) => void;
    const resetting = resetCodexQuotaWithConfirmation(file, () => new Promise((resolve) => { decide = resolve; }));
    expect(upstreamCalls).toHaveLength(0);
    expect(getQuotaCacheSnapshot()[key]).toBe(quota);
    decide(true);
    expect(await resetting).toBe('success');
    expect(upstreamCalls.filter((request) => request.url.endsWith('/consume'))).toHaveLength(1);
  });

  it('keeps disabled credentials and pending requests unavailable', async () => {
    expect(canResetCodexQuota({ ...file, disabled: true }, previous)).toBe(false);
    expect(await resetCodexQuotaWithConfirmation({ ...file, disabled: true }, async () => true)).toBe('cancelled');
    updateQuotaCache({ [key]: { ...previous, status: 'loading' } });
    expect(canResetCodexQuota(file, getQuotaCacheSnapshot()[key])).toBe(false);
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('cancelled');
    expect(upstreamCalls).toHaveLength(0);
  });

  it('reports a failed reset and allows retry after a new confirmation', async () => {
    consumeError = true;
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('error');
    expect(getQuotaCacheSnapshot()[key]).toMatchObject({
      rows: previous.rows, actionResult: { action: 'reset', status: 'error', error: 'HTTP 409: reset denied' },
    });
    expect(canResetCodexQuota(file, getQuotaCacheSnapshot()[key])).toBe(true);
    const callsBeforeCancel = upstreamCalls.length;
    expect(await resetCodexQuotaWithConfirmation(file, async () => false)).toBe('cancelled');
    expect(upstreamCalls).toHaveLength(callsBeforeCancel);
    expect(upstreamCalls.filter((request) => request.url.endsWith('/consume'))).toHaveLength(1);
    consumeError = false;
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('success');
    expect(upstreamCalls.filter((request) => request.url.endsWith('/consume'))).toHaveLength(2);
  });

  it('requires a refresh if usage loads but the remaining credit list cannot be verified', async () => {
    creditRefreshError = true;
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('refresh-error');
    expect(getQuotaCacheSnapshot()[key].actionResult?.error).toContain('credits unavailable');
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('cancelled');
    expect(upstreamCalls.filter(request => request.url.endsWith('/consume'))).toHaveLength(1);
  });

  it('blocks further redemption after a failed follow-up refresh until quota is fetched again', async () => {
    refreshError = true;
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('refresh-error');
    expect(getQuotaCacheSnapshot()[key]).toMatchObject({
      rows: previous.rows, actionResult: { action: 'reset', status: 'refresh-error', error: 'HTTP 503: usage unavailable' },
    });
    expect(canResetCodexQuota(file, getQuotaCacheSnapshot()[key])).toBe(false);
    expect(await resetCodexQuotaWithConfirmation(file, async () => true)).toBe('cancelled');
    expect(upstreamCalls.filter((request) => request.url.endsWith('/consume'))).toHaveLength(1);
  });

  it('keeps application confirmations out of native and browser dialog APIs', async () => {
    for (const name of ['QuotaPage', 'AuthFileManagementPage', 'ApiAccessPage', 'ThinkingAliasesPage', 'UsageRecordsPage']) {
      const source = await Bun.file(new URL('../src/pages/' + name + '.tsx', import.meta.url)).text();
      expect(source).not.toContain('window.confirm');
      expect(source).not.toContain('@tauri-apps/plugin-dialog');
    }
  });
});
