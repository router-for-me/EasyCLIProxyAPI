import { expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { I18nProvider, translate } from '../src/i18n';
import { HomeOverviewCards } from '../src/pages/HomeOverviewCards';
import { requestRateColor } from '../src/services/authFileRequests';
import type { HomeOverviewSnapshot } from '../src/services/homeOverview';
import type { UsageRangeSelection } from '../src/services/usageRange';

const snapshot = (rate: number | null): HomeOverviewSnapshot => ({
  usage: {
    totalRequests: rate == null ? 0 : 100,
    successCount: rate ?? 0,
    failureCount: rate == null ? 0 : 100 - rate,
    canceledCount: 0,
    successRate: rate,
  },
  credentials: null,
  providerKeys: null,
  models: null,
  errors: {},
});

const render = (rate: number | null, usageRange?: UsageRangeSelection) => renderToStaticMarkup(
  <I18nProvider>
    <HomeOverviewCards snapshot={snapshot(rate)} usageRange={usageRange} loading={false} coreReady onRefresh={() => {}} />
  </I18nProvider>,
);

it('colors the success meter continuously from red through yellow to green', () => {
  expect(render(100)).toContain(`--stat-color:${requestRateColor(1)}`);
  expect(render(50)).toContain(`--stat-color:${requestRateColor(0.5)}`);
  expect(render(0)).toContain(`--stat-color:${requestRateColor(0)}`);
  expect(render(95)).not.toContain('home-stat-card warning');
  expect(render(null)).not.toContain('--stat-color');
});

it('colors credential availability with the same scale and keeps unknown availability empty', () => {
  for (const available of [0, 5, 10]) {
    const data = { ...snapshot(null), credentials: { total: 10, available, unavailable: 10 - available, unknown: 0 } };
    const html = renderToStaticMarkup(<I18nProvider><HomeOverviewCards snapshot={data} loading={false} coreReady onRefresh={() => {}} /></I18nProvider>);
    expect(html).toContain(`--stat-color:${requestRateColor(available / 10)}`);
  }
  const data = { ...snapshot(null), credentials: { total: 10, available: 0, unavailable: 0, unknown: 10 } };
  const html = renderToStaticMarkup(<I18nProvider><HomeOverviewCards snapshot={data} loading={false} coreReady onRefresh={() => {}} /></I18nProvider>);
  expect(html).not.toContain('--stat-color');
  expect(html).not.toContain('role="meter"');
});

it('displays the synced usage range label in the overview heading', () => {
  expect(render(80)).toContain(`data-overview-period="24h"`);
  expect(render(80)).toContain(translate('en', 'usage.range.24h'));

  for (const [range, key] of [
    ['4h', 'usage.range.4h'],
    ['today', 'usage.range.today'],
    ['7d', 'usage.range.7d'],
    ['30d', 'usage.range.30d'],
    ['all', 'usage.range.all'],
  ] as const) {
    const html = render(80, { range, customStart: '', customEnd: '' });
    expect(html).toContain(`data-overview-period="${range}"`);
    expect(html).toContain(translate('en', key));
  }

  const emptyCustom = render(80, { range: 'custom', customStart: '', customEnd: '' });
  expect(emptyCustom).toContain('data-overview-period="custom"');
  expect(emptyCustom).toContain(translate('en', 'usage.range.custom'));

  const boundedCustom = render(80, {
    range: 'custom',
    customStart: '2026-12-04T09:00',
    customEnd: '2026-12-04T21:30',
  });
  expect(boundedCustom).toContain('data-overview-period="custom"');
  expect(boundedCustom).toContain('title="');
  expect(boundedCustom).toContain('09:00');
  expect(boundedCustom).toContain('21:30');
});
