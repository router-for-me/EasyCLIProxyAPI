import { expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { AuthFileQuotaPanel } from '../src/components/AuthFileQuotaPanel';
import { I18nProvider } from '../src/i18n';
import { parsePluginCredentialQuota } from '../src/services/pluginCredentialQuota';
import type { AuthFile, QuotaState } from '../src/services/quotaService';

const renderDense = (quota: QuotaState, file: AuthFile = { name: 'test.json', auth_index: 'test', provider: 'codex' }, busy = false) =>
  renderToStaticMarkup(<I18nProvider><AuthFileQuotaPanel file={file} quota={quota}
    compact dense disabled={busy || file.disabled === true} onRefresh={() => {}} onReset={() => {}} /></I18nProvider>);

it('keeps window percentages, reset times and additional windows available in dense mode', () => {
  const html = renderDense({ status: 'success', rows: [
    { label: '5h', remainingPercent: 140, reset: '10:30', detail: 'Window detail' },
    { label: 'weekly', remainingPercent: null, reset: 'Friday' },
    { label: 'extra', remainingPercent: 0, reset: 'Monday' },
  ] });
  expect(html).toContain('credential-quota-dense');
  expect(html).toContain('aria-valuenow="100"');
  expect(html).not.toContain('140%');
  expect(html).toContain('credential-quota-row unknown');
  expect(html).toContain('Remaining quota unknown');
  expect(html.match(/class="credential-quota-track"/g)).toHaveLength(2);
  expect(html).toContain('title="10:30">10:30</small>');
  expect(html).toContain('Window detail');
  expect(html).toContain('<details class="credential-quota-more">');
  expect(html).toContain('extra');
});

it('keeps both Antigravity windows compact when the weekly detail is long', () => {
  const weeklyDetail = 'You have used some of your weekly limit, it will fully refresh in 6 days, 13 hours.';
  const html = renderDense({ status: 'success', rows: [
    { label: 'Gemini models · 5-hour limit', remainingPercent: 100, quotaAvailable: true, detail: 'Gemini models' },
    { label: 'Gemini models · Weekly limit', remainingPercent: 67, detail: weeklyDetail },
  ] }, { name: 'antigravity.json', provider: 'antigravity' });
  expect(html).not.toContain('is-wide-row');
  expect(html).toContain(`title="${weeklyDetail}"`);
  expect(html.match(/role="progressbar"/g)).toHaveLength(2);
});

it('keeps plugin summary values compact without empty quota tracks', () => {
  const html = renderDense(parsePluginCredentialQuota({ summary: [
    { label: 'Platform cash balance', value: 99.87, format: 'currency', currency: 'CNY' },
    { label: 'Total spending', value: 3.13, format: 'currency', currency: 'CNY' },
    { label: 'Plus expires on 2026-12-26 19:53', value: 100, unit: '%' },
  ] }));
  expect(html).toContain('99.87');
  expect(html).toContain('3.13');
  expect(html).toContain('Plus expires on 2026-12-26 19:53');
  expect(html).toContain('100 %');
  expect(html).not.toContain('is-wide-row');
  expect(html).not.toContain('credential-quota-track');
  expect(html).not.toContain('<strong>—');
});

it('shows reset credits beside the button while preserving applicability and expiry', () => {
  const html = renderDense({ status: 'success', rows: [{ label: '5h', remainingPercent: 0 }],
    resetCredits: 2, resetCreditItems: [{ id: 'card', expiresAt: '2030-01-01T00:00:00Z' }], resetCreditsApplicable: 0, subscriptionActiveUntil: '2030-01-01T00:00:00Z',
  });
  const resetButton = html.match(/<button[^>]*credential-quota-reset[^>]*>[\s\S]*?<\/button>/)?.[0];
  expect(resetButton).toContain('Reset');
  expect(html).not.toContain('Manual resets');
  expect(resetButton).not.toContain('disabled=""');
  expect(html).not.toContain('Currently applicable: 0');
  expect(html).toContain('Subscription expires');
});

it('does not confuse a busy list with a disabled credential or discard cached quota', () => {
  const idle = renderDense({ status: 'idle', rows: [] }, undefined, true);
  expect(idle).toContain('Quota has not been fetched');
  expect(idle).not.toContain('Disabled');
  const disabled = renderDense({ status: 'idle', rows: [] }, { name: 'test.json', disabled: true });
  expect(disabled).toContain('Disabled');
  const cached = renderDense({ status: 'success', rows: [{ label: '5h', remainingPercent: 75 }] },
    { name: 'test.json', disabled: true }, true);
  expect(cached).toContain('aria-valuenow="75"');
});

it('keeps raw failures accessible without manufacturing progress in dense error and loading states', () => {
  const failed = renderDense({ status: 'error', rows: [], error: 'upstream diagnostic details' });
  expect(failed).toContain('<details class="credential-quota-error-details">');
  expect(failed).toContain('title="upstream diagnostic details"');
  expect(failed).toContain('<small>upstream diagnostic details</small>');
  expect(failed).not.toContain('role="progressbar"');
  const pending = renderDense({ status: 'loading', rows: [], pendingAction: 'reset' });
  expect(pending).toContain('aria-busy="true"');
  expect(pending).toContain('indeterminate');
  expect(pending).not.toContain('aria-valuenow');
});
