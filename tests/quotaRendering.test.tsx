import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider } from '../src/i18n';
import { QuotaCard } from '../src/pages/QuotaPage';
import { quotaRowsFor, formatQuotaTimestamp } from '../src/services/quotaService';
import type { QuotaState } from '../src/services/quotaService';

const render = (quota: QuotaState, provider = 'codex') => renderToStaticMarkup(
  <I18nProvider><QuotaCard file={{ name: 'test.json', auth_index: 'test', provider }} quota={quota} onRefresh={() => {}} onReset={() => {}} /></I18nProvider>,
);

describe('quota card rendering', () => {
  it('keeps invalid percentages unknown instead of drawing a malformed meter', () => {
    for (const remainingPercent of [NaN, Infinity, -Infinity]) {
      const html = render({ status: 'success', rows: [{ label: 'Window', remainingPercent }] });
      expect(html).not.toContain('real-quota-track');
      expect(html).not.toContain('NaN');
      expect(html).not.toContain('Infinity');
    }
  });
  it('当前适用次数为零时仍可重置，并保留额度详情', () => {
    const html = render({
      status: 'success', rows: [], resetCredits: 2, resetCreditItems: [{ id: 'card', expiresAt: '2030-01-01T00:00:00Z' }], resetCreditsApplicable: 0,
      resetCreditsError: 'temporary failure', subscriptionActiveUntil: '2030-01-01T00:00:00Z',
    });
    expect(html).toMatch(/<button[^>]*title="Reset Quota"[^>]*>Reset Quota<\/button>/);
    expect(html).not.toMatch(/<button[^>]*disabled=""[^>]*>Reset Quota<\/button>/);
    expect(html).not.toContain('No applicable reset credits');
    expect(html).not.toContain('Currently applicable: 0');
    expect(html).not.toContain('temporary failure');
    expect(html).toContain('Expires 01/01/2030, 00:00');
    expect(html).not.toContain('Subscription expires:');
  });

  it('does not draw the credit summary box when there is nothing to show in it', () => {
    const rows = [{ label: 'Window', remainingPercent: 50 }];
    for (const provider of ['claude', 'codex']) {
      expect(render({ status: 'success', rows }, provider)).not.toContain('quota-reset-credit-summary');
      // A failed reset-credit lookup is reported as a floating notice, not inside the card.
      expect(render({ status: 'success', rows, resetCreditsError: 'Unable to read reset grants' }, provider))
        .not.toContain('quota-reset-credit-summary');
    }
    expect(render({ status: 'success', rows, creditBalance: '0' })).toContain('quota-reset-credit-summary');
    expect(render({ status: 'success', rows, creditsUnlimited: true })).toContain('quota-reset-credit-summary');
    expect(render({ status: 'success', rows, resetCreditExpiries: ['2030-10-10T00:00:00Z'] }, 'claude'))
      .toContain('quota-reset-credit-summary');
  });

  it.each(['error', 'refresh-error', 'cooldown-error'] as const)('重置结果为 %s 时仅在未消费时允许重试', (status) => {
    const html = render({
      status: 'success', rows: [], resetCredits: 2, resetCreditItems: [{ id: 'card', expiresAt: '2030-01-01T00:00:00Z' }],
      actionResult: { action: 'reset', status, error: 'temporary failure' },
    });
    expect(html).toMatch(/<button[^>]*title="Reset Quota"[^>]*>Reset Quota<\/button>/);
    expect(/<button[^>]*disabled=""[^>]*>Reset Quota<\/button>/.test(html)).toBe(status !== 'error');
    expect(html).not.toContain('temporary failure');
  });

  it('xAI 付费账号保留额度说明和刷新入口，不显示可用性测试', () => {
    const html = render({ status: 'success', rows: [{ label: 'Paid API account', remainingPercent: null, detail: 'Upstream did not provide remaining quota' }] }, 'xai');
    expect(html).toContain('Upstream did not provide remaining quota');
    expect(html).not.toContain('real-quota-track');
    expect(html).not.toContain('Test availability');
    expect(html).toContain('Fetch or refresh quota');
  });

  it('xAI 探测成功显示可用说明，100% 额度保留刷新按钮', () => {
    const healthy = render({
      status: 'success', rows: quotaRowsFor('xai', { mode: 'paid-health' }),
    }, 'xai');
    expect(healthy).toContain('Paid API chat is available');
    expect(healthy).not.toContain('real-quota-track');
    const full = render({
      status: 'success', rows: quotaRowsFor('xai', { config: { creditUsagePercent: 0 } }),
    }, 'xai');
    expect(full).toContain('100% remaining');
    expect(full).toContain('width:100%');
    expect(full).not.toContain('disabled=""');
  });
  it('Grok 套餐、未知周额度和预付余额可通过现有卡片完整显示', () => {
    const html = render({ status: 'success', plan: 'SuperGrok Heavy', rows: quotaRowsFor('xai', {
      weekly: { config: { currentPeriod: { type: 'weekly', end: '2030-01-08T00:00:00Z' }, prepaidBalance: 250 } },
      monthly: { config: { monthlyLimit: 10000, used: 2500 } },
    }) }, 'xai');
    expect(html).toContain('SuperGrok Heavy');
    expect(html).toContain('Weekly limit');
    expect(html).toContain('Prepaid balance');
    expect(html).toContain('$2.50');
    expect(html.match(/75% remaining/g)).toHaveLength(1);
    expect(html.match(/real-quota-track/g)).toHaveLength(1);
  });
  it('缓存中的原始重置时间提供动态提示，过期额度不伪造为已恢复', () => {
    const html = render({ status: 'success', rows: [{ label: '5h', remainingPercent: 0, resetAtMs: Date.parse('2020-01-01T00:00:00Z') }] });
    expect(html).toContain('Reset time reached; refresh to verify');
    expect(html).toContain('0% remaining');
  });

  it('Kimi 免费账号取不到额度时只显示卡片内失败状态', () => {
    const html = render({ status: 'error', rows: [], error: 'free account cannot access quota' }, 'kimi');
    expect(html).toContain('quota-card-error');
    expect(html).not.toContain('app-notice-entry');
  });

  it('renders credential note on quota cards and shows edit trigger when onSaveNote is provided', () => {
    const withNote = renderToStaticMarkup(
      <I18nProvider>
        <QuotaCard
          file={{ name: 'codex-team.json', provider: 'codex', note: 'Team Account A' }}
          quota={{ status: 'success', rows: [] }}
          onRefresh={() => {}}
          onSaveNote={() => {}}
        />
      </I18nProvider>,
    );
    expect(withNote).toContain('quota-account-note');
    expect(withNote).toContain('Team Account A');
    expect(withNote).toContain('quota-note-edit');
    expect(withNote).toContain('Edit note');

    const withoutNote = renderToStaticMarkup(
      <I18nProvider>
        <QuotaCard
          file={{ name: 'codex-empty.json', provider: 'codex' }}
          quota={{ status: 'success', rows: [] }}
          onRefresh={() => {}}
          onSaveNote={() => {}}
        />
      </I18nProvider>,
    );
    expect(withoutNote).not.toContain('quota-account-note');
    expect(withoutNote).toContain('Add note');
  });
});
