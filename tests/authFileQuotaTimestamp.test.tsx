import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { AuthFileQuotaPanel } from '../src/components/AuthFileQuotaPanel';
import { getCurrentLocale, I18nProvider, setCurrentLocale, type AppLocale } from '../src/i18n';
import { QuotaCard } from '../src/pages/QuotaPage';
import type { AuthFile, QuotaState } from '../src/services/quotaService';

const timestamp = Date.parse('2001-02-03T04:05:06.000Z');
const resetAt = Date.parse('2001-02-04T04:05:06.000Z');
const success: QuotaState = {
  status: 'success', fetchedAt: timestamp, serverTimeOffsetMs: 10_800_000,
  rows: [{ label: '5h', remainingPercent: 45, resetAtMs: resetAt }],
};
const dateOptions: Intl.DateTimeFormatOptions = {
  year: 'numeric', month: '2-digit', day: '2-digit',
  hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23',
};

const renderPanel = (
  quota: QuotaState,
  file: AuthFile = { name: 'test.json', provider: 'codex' },
  layout: { compact?: boolean; dense?: boolean } = { compact: true, dense: true },
  locale: AppLocale = 'en',
) => {
  const originalWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const originalLocale = getCurrentLocale();
  try {
    Object.defineProperty(globalThis, 'window', {
      configurable: true,
      value: { localStorage: { getItem: () => locale }, navigator: { language: locale, languages: [locale] } },
    });
    return renderToStaticMarkup(
      <I18nProvider><AuthFileQuotaPanel file={file} quota={quota} disabled={false} onRefresh={() => {}} {...layout} /></I18nProvider>,
    );
  } finally {
    if (originalWindow) Object.defineProperty(globalThis, 'window', originalWindow);
    else Reflect.deleteProperty(globalThis, 'window');
    setCurrentLocale(originalLocale);
  }
};

const updatedMarkup = (html: string) => html.match(/<div class="credential-quota-updated">.*?<\/div>/)?.[0];

describe('credential quota refresh timestamp', () => {
  it.each([
    ['dense compact', { compact: true, dense: true }],
    ['compact', { compact: true }],
    ['dense', { dense: true }],
    ['full', {}],
  ])('shows the local snapshot date and time in %s panels, separate from quota reset', (_, layout) => {
    const html = renderPanel(success, undefined, layout);
    const updated = updatedMarkup(html);
    const localTime = new Intl.DateTimeFormat('en', dateOptions).format(timestamp);
    expect(updated).toBe(`<div class="credential-quota-updated">Quota updated <time dateTime="${new Date(timestamp).toISOString()}">${localTime}</time></div>`);
    expect(updated).not.toContain(new Date(resetAt).toISOString());
    expect(html).toContain('5h');
    expect(html).toContain('45%');
  });

  it.each([
    ['zh-CN', '额度更新于'],
    ['zh-TW', '額度更新於'],
    ['en', 'Quota updated'],
    ['ja', 'クォータ更新：'],
    ['ru', 'Квота обновлена'],
    ['pt-BR', 'Cota atualizada'],
  ] as const)('uses the %s label and local date/time format', (locale, label) => {
    const updated = updatedMarkup(renderPanel(success, undefined, undefined, locale));
    expect(updated).toContain(label);
    expect(updated).toContain(new Intl.DateTimeFormat(locale, dateOptions).format(timestamp));
    expect(updated).toContain(`dateTime="${new Date(timestamp).toISOString()}"`);
  });

  it('uses the native quota provider classification and never adds this label to other providers or QuotaPage', () => {
    for (const file of [
      { provider: 'CODEX' }, { type: 'codex' }, { account_type: 'codex' },
      { provider: 'codex', supports_quota: true, quota_plugin_id: 'override' },
    ]) {
      expect(updatedMarkup(renderPanel(success, file))).toBeDefined();
    }
    for (const file of [
      { provider: 'antigravity' }, { provider: 'claude' }, { provider: 'kimi' },
      { provider: 'gemini', supports_quota: true }, {},
    ]) {
      expect(updatedMarkup(renderPanel(success, file))).toBeUndefined();
    }
    const quotaPage = renderToStaticMarkup(
      <I18nProvider><QuotaCard file={{ name: 'test.json', provider: 'codex' }} quota={success} onRefresh={() => {}} /></I18nProvider>,
    );
    expect(quotaPage).not.toContain('credential-quota-updated');
    expect(quotaPage).not.toContain('Quota updated');
  });

  it.each(['idle', 'loading', 'error'] as const)('does not present a stale timestamp when status is %s', (status) => {
    expect(updatedMarkup(renderPanel({ ...success, status }))).toBeUndefined();
  });

  it('omits missing, nonnumeric, nonfinite and out-of-range timestamps without throwing', () => {
    for (const fetchedAt of [undefined, null, '1', NaN, Infinity, -Infinity, 8.64e15 + 1, -8.64e15 - 1]) {
      const html = renderPanel({ ...success, fetchedAt: fetchedAt as number | undefined });
      expect(updatedMarkup(html)).toBeUndefined();
      expect(html).not.toContain('Invalid Date');
    }
  });

  it('accepts the epoch, updates when fetchedAt changes and shows dates even for old snapshots', () => {
    const first = updatedMarkup(renderPanel({ ...success, fetchedAt: 0 }));
    const second = updatedMarkup(renderPanel({ ...success, fetchedAt: timestamp }));
    expect(first).toContain('dateTime="1970-01-01T00:00:00.000Z"');
    expect(first).toContain(new Intl.DateTimeFormat('en', dateOptions).format(0));
    expect(second).toContain('dateTime="2001-02-03T04:05:06.000Z"');
    expect(first).not.toEqual(second);
  });
});
