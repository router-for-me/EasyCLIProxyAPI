import { describe, expect, it } from 'bun:test';
import { renderToStaticMarkup } from 'react-dom/server';
import { AuthFileQuotaPanel } from '../src/components/AuthFileQuotaPanel';
import { AuthFileUsageSummary } from '../src/components/AuthFileUsageSummary';
import { I18nProvider } from '../src/i18n';
import { QuotaCard } from '../src/pages/QuotaPage';
import {
  buildQuotaWindowRanges,
  DAY_SECONDS,
  estimateWindowUsage,
  FIVE_HOUR_SECONDS,
  formatCompactUsageCount,
  formatInlineWindowUsage,
  inferQuotaWindowDefinition,
  matchesModelScope,
  MONTH_SECONDS,
  credentialHistoryBounds,
  formatWindowTimeRange,
  WEEK_SECONDS,
  type QuotaWindowUsageEntry,
} from '../src/services/credentialWindowUsage';

describe('credential window quota usage & forecast', () => {
  const fixedNowMs = Date.parse('2026-11-28T12:00:00Z');

  it('infers 5h, daily, weekly, monthly, model-scoped, and non-window credit definitions across locales', () => {
    const fiveHour = inferQuotaWindowDefinition(
      { label: '5 小时限额', remainingPercent: 72, resetAtMs: fixedNowMs + 7_200_000 },
      0,
      'codex',
      fixedNowMs,
    );
    expect(fiveHour.kind).toBe('five_hour');
    expect(fiveHour.durationSeconds).toBe(FIVE_HOUR_SECONDS);
    expect(fiveHour.windowMode).toBe('fixed');
    expect(fiveHour.semanticGroup).toBe('standard');
    expect(fiveHour.usedPercent).toBe(28);
    expect(fiveHour.cycleEndMs).toBe(fixedNowMs + 7_200_000);
    expect(fiveHour.cycleStartMs).toBe(fixedNowMs + 7_200_000 - FIVE_HOUR_SECONDS * 1000);

    const weekly = inferQuotaWindowDefinition(
      { label: 'Weekly limit', remainingPercent: 58, resetAtMs: fixedNowMs + 345_600_000 },
      1,
      'codex',
      fixedNowMs,
    );
    expect(weekly.kind).toBe('weekly');
    expect(weekly.durationSeconds).toBe(WEEK_SECONDS);
    expect(weekly.windowMode).toBe('fixed');

    const daily = inferQuotaWindowDefinition(
      { label: '每日限额', remainingPercent: 63, resetAtMs: fixedNowMs + 3_600_000 },
      0,
      'devin',
      fixedNowMs,
    );
    expect(daily.kind).toBe('daily');
    expect(daily.durationSeconds).toBe(DAY_SECONDS);

    const monthlyRolling = inferQuotaWindowDefinition(
      { label: '月度总额度', remainingPercent: 75 },
      0,
      'kimi',
      fixedNowMs,
    );
    expect(monthlyRolling.kind).toBe('monthly');
    expect(monthlyRolling.durationSeconds).toBe(MONTH_SECONDS);
    expect(monthlyRolling.windowMode).toBe('rolling');

    const modelScoped = inferQuotaWindowDefinition(
      {
        label: 'Gemini Models · 5h',
        groupLabel: 'Gemini Models',
        windowLabel: '5h',
        remainingPercent: 80,
        resetAtMs: fixedNowMs + 3_600_000,
      },
      0,
      'antigravity',
      fixedNowMs,
    );
    expect(modelScoped.semanticGroup).toBe('model');
    expect(modelScoped.modelScope).toEqual({
      kind: 'family',
      family: 'gemini',
      label: 'Gemini Models',
    });
    expect(matchesModelScope('gemini-3-pro', modelScoped.modelScope)).toBe(true);
    expect(matchesModelScope('claude-sonnet-4-6', modelScoped.modelScope)).toBe(false);

    const cloudCredits = inferQuotaWindowDefinition(
      {
        kind: 'cloud-credits',
        label: 'Cloud session credits',
        remainingPercent: 76.5,
        detail: 'Used $23.50 · Limit $100.00 · Remaining $76.50',
      },
      2,
      'claude',
      fixedNowMs,
    );
    expect(cloudCredits.windowMode).toBe('non_window');
    expect(cloudCredits.semanticGroup).toBe('other');
  });

  it('builds current and previous window intervals for fixed and rolling modes', () => {
    const fixedDef = inferQuotaWindowDefinition(
      { label: '5h', remainingPercent: 60, resetAtMs: fixedNowMs + 3_600_000 },
      0,
      'codex',
      fixedNowMs,
    );
    const fixedRanges = buildQuotaWindowRanges(fixedDef, fixedNowMs);
    expect(fixedRanges.current).toEqual({
      fromMs: fixedNowMs + 3_600_000 - 18_000_000,
      toMs: fixedNowMs,
    });
    expect(fixedRanges.previous).toEqual({
      period: 'previous',
      fromMs: fixedNowMs + 3_600_000 - 36_000_000,
      toMs: fixedNowMs + 3_600_000 - 18_000_000,
    });

    const rollingDef = inferQuotaWindowDefinition(
      { label: 'Weekly', remainingPercent: 40 },
      0,
      'kimi',
      fixedNowMs,
    );
    const rollingRanges = buildQuotaWindowRanges(rollingDef, fixedNowMs);
    expect(rollingRanges.current).toEqual({
      fromMs: fixedNowMs - WEEK_SECONDS * 1000,
      toMs: fixedNowMs,
    });
    expect(rollingRanges.previous).toEqual({
      period: 'previous_equal_range',
      fromMs: fixedNowMs - 2 * WEEK_SECONDS * 1000,
      toMs: fixedNowMs - WEEK_SECONDS * 1000,
    });
  });

  it('projects window forecast from used quota ratio or falls back to previous window actuals', () => {
    const quotaRatioForecast = estimateWindowUsage({
      usedPercent: 25,
      current: { totalRequests: 40, totalTokens: 1_500_000, estimatedCost: 4.25 },
      previous: { totalRequests: 120, totalTokens: 4_000_000, estimatedCost: 11.0 },
    });
    expect(quotaRatioForecast).toEqual({
      requests: 160,
      tokens: 6_000_000,
      cost: 17,
      basis: 'quota',
    });

    const previousFallback = estimateWindowUsage({
      usedPercent: 0,
      current: { totalRequests: 0, totalTokens: 0, estimatedCost: 0 },
      previous: { totalRequests: 95, totalTokens: 3_200_000, estimatedCost: 9.6 },
    });
    expect(previousFallback).toEqual({
      requests: 95,
      tokens: 3_200_000,
      cost: 9.6,
      basis: 'previous',
    });
  });

  it('renders inline per-window consumed cost/tokens and forecast on AuthFileQuotaPanel and QuotaCard', () => {
    const def = inferQuotaWindowDefinition(
      { label: '5h', remainingPercent: 72, resetAtMs: fixedNowMs + 7_200_000 },
      0,
      'codex',
      fixedNowMs,
    );
    const entry: QuotaWindowUsageEntry = {
      definition: def,
      current: {
        fromMs: fixedNowMs - 10_800_000,
        toMs: fixedNowMs,
        matched: true,
        totalRequests: 48,
        successCount: 47,
        failureCount: 1,
        totalTokens: 27_900_000,
        estimatedCost: 15.86,
        pricedRequests: 48,
        successRate: 97.9,
      },
      previous: null,
      previousPeriod: 'previous',
      forecast: {
        requests: 171,
        tokens: 99_600_000,
        cost: 56.64,
        basis: 'quota',
      },
    };
    const map = new Map([[0, entry]]);
    const quotaState = {
      status: 'success' as const,
      rows: [{ label: '5h', remainingPercent: 72, resetAtMs: fixedNowMs + 7_200_000 }],
    };

    const panelHtml = renderToStaticMarkup(
      <I18nProvider>
        <AuthFileQuotaPanel
          compact
          dense
          file={{ name: 'codex.json', provider: 'codex' }}
          quota={quotaState}
          windowUsage={map}
          disabled={false}
          onRefresh={() => {}}
        />
      </I18nProvider>,
    );
    expect(panelHtml).toContain('$15.86 / 27.9M');
    expect(panelHtml).toContain('$56.64 / 99.6M');
    expect(panelHtml).toContain('credential-quota-window-usage');

    const cardHtml = renderToStaticMarkup(
      <I18nProvider>
        <QuotaCard
          file={{ name: 'codex.json', provider: 'codex' }}
          quota={quotaState}
          windowUsage={map}
          onRefresh={() => {}}
        />
      </I18nProvider>,
    );
    expect(cardHtml).toContain('$15.86 / 27.9M');
    expect(cardHtml).toContain('$56.64 / 99.6M');
  });

  it('enriches AuthFileUsageSummary with historical tokens and cost when available', () => {
    const html = renderToStaticMarkup(
      <I18nProvider>
        <AuthFileUsageSummary
          file={{ success: 368, failed: 2 }}
          history={{
            authIndex: 'mock-codex-1',
            totalRequests: 370,
            successCount: 368,
            failureCount: 2,
            totalTokens: 52_900_000,
            estimatedCost: 22.45,
            pricedRequests: 370,
            successRate: 99.5,
            firstSeenMs: fixedNowMs - 86_400_000,
            lastSeenMs: fixedNowMs,
          }}
        />
      </I18nProvider>,
    );
    expect(html).toContain('52.9M');
    expect(html).toContain('$22.45');
    expect(formatCompactUsageCount(1_250_000)).toBe('1.3M');
    expect(formatInlineWindowUsage({ cost: 2.2, tokens: 52_700_000, requests: 12 })).toBe('$2.20 / 52.7M');
  });

  it('prefers exact history timestamps and displays single-request histories', () => {
    const timeline = [{ hour: '2026-04-01-14-00', requests: 2, success: 2, failure: 0, canceled: 0, tokens: 100 }];
    const firstSeenMs = new Date(2026, 3, 1, 14, 3, 12, 123).getTime();
    const lastSeenMs = firstSeenMs + 65000;
    expect(credentialHistoryBounds({ timeline, firstSeenMs, lastSeenMs })).toEqual({ firstSeenMs, lastSeenMs });
    expect(credentialHistoryBounds({ timeline, firstSeenMs: null, lastSeenMs: null }))
      .toEqual({ firstSeenMs: null, lastSeenMs: null });
    expect(formatWindowTimeRange(firstSeenMs, firstSeenMs, 'en-US')).toContain('14:03');
  });

  it('parses both 30-minute and legacy hourly timeline buckets into history bounds', () => {
    const point = (hour: string) => ({
      hour,
      requests: 1,
      success: 1,
      failure: 0,
      canceled: 0,
      tokens: 100,
      inputTokens: 60,
      outputTokens: 40,
      reasoningTokens: 0,
      cacheReadTokens: 0,
      cacheCreationTokens: 0,
      models: [],
    });

    const parseTimelineBounds = (timeline: ReturnType<typeof point>[]) => credentialHistoryBounds({ timeline });
    const halfHourBounds = parseTimelineBounds([point('2026-04-01-14-00'), point('2026-04-01-15-30')]);
    expect(halfHourBounds).toEqual({
      firstSeenMs: new Date(2026, 3, 1, 14, 0, 0).getTime(),
      lastSeenMs: new Date(2026, 3, 1, 15, 59, 59).getTime(),
    });

    const singleHalfHour = parseTimelineBounds([point('2026-04-01-14-00')]);
    expect(singleHalfHour).toEqual({
      firstSeenMs: new Date(2026, 3, 1, 14, 0, 0).getTime(),
      lastSeenMs: new Date(2026, 3, 1, 14, 29, 59).getTime(),
    });

    const legacyHourlyBounds = parseTimelineBounds([point('2026-04-01-14'), point('2026-04-01-16')]);
    expect(legacyHourlyBounds).toEqual({
      firstSeenMs: new Date(2026, 3, 1, 14, 0, 0).getTime(),
      lastSeenMs: new Date(2026, 3, 1, 16, 59, 59).getTime(),
    });

    expect(parseTimelineBounds([])).toEqual({ firstSeenMs: null, lastSeenMs: null });
    expect(parseTimelineBounds([point('2026-02-31-10-00')])).toEqual({ firstSeenMs: null, lastSeenMs: null });
    expect(parseTimelineBounds([point('invalid')])).toEqual({ firstSeenMs: null, lastSeenMs: null });
  });
});
