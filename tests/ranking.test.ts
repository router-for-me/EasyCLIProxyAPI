import { describe, expect, test } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { supportedLocales, translate } from '../src/i18n';
import { rankingEn } from '../src/i18n/ranking';
import { createBrowserMockRuntime } from '../src/mocks/browserMockRuntime';
import {
  RANKING_BOARDS,
  computePreviewModelShares,
  computeRankingMetricRatio,
  describeRankingRollover,
  describeRankingSyncInterval,
  describeRankingWindow,
  filterRankingEntries,
  formatCompactServerId,
  formatRankingCount,
  formatRankingCurrency,
  formatRankingDuration,
  formatRankingExactCount,
  formatRankingExactCurrency,
  formatRankingExactMetric,
  formatRankingMetric,
  isRankingBoard,
  isRankingPeriod,
  normalizeRankingSyncIntervalSeconds,
  parseRankingRpcError,
  rankingDayTone,
  rankingIntervalToSliderPos,
  rankingParticipationTone,
  sliderPosToRankingInterval,
  splitRankingSyncInterval,
  type RankingCompleteOutcome,
  type RankingLeaderboardEntry,
  type RankingLeaderboardResponse,
  type RankingPreviewSnapshot,
  type RankingReportItem,
  type RankingStatus,
  type RankingSyncResult,
} from '../src/types/ranking';
import { resolveRankingClient, resolveRankingClients } from '../src/pages/ranking/RankingClients';

describe('ranking helpers', () => {
  test('formatRankingCount preserves BigInt precision beyond MAX_SAFE_INTEGER', () => {
    expect(formatRankingCount(null, 'en')).toBe('—');
    expect(formatRankingCount('', 'en')).toBe('—');
    expect(formatRankingCount('0', 'en')).toBe('0');
    expect(formatRankingCount('999', 'en')).toBe('999');
    expect(formatRankingCount('1000', 'en')).toBe('1.00 K');
    expect(formatRankingCount('1250000', 'en')).toBe('1.25 M');
    expect(formatRankingCount('999999', 'en')).toBe('1.00 M');
    expect(formatRankingCount('12500000', 'zh-CN')).toBe('12.50 M');
    expect(formatRankingCount('125000000', 'zh-CN')).toBe('125.00 M');
    expect(formatRankingCount('3912000000', 'zh-CN')).toBe('3.91 B');
    expect(formatRankingCount('125000000', 'zh-TW')).toBe('125.00 M');
    // Beyond 2^53 - 1 (9_007_199_254_740_991)
    expect(formatRankingCount('12345678901234567', 'en')).toBe('12345.68 T');
    expect(formatRankingExactCount('9007199254740993')).toBe('9,007,199,254,740,993');
  });

  test('formatRankingDuration switches cleanly across ms, s, m, h, d', () => {
    expect(formatRankingDuration(null)).toBe('—');
    expect(formatRankingDuration('0')).toBe('0 ms');
    expect(formatRankingDuration('0.4')).toBe('<1 ms');
    expect(formatRankingDuration('842.4')).toBe('842 ms');
    expect(formatRankingDuration('999.6')).toBe('1 s');
    expect(formatRankingDuration('1450')).toBe('1.45 s');
    expect(formatRankingDuration('12840')).toBe('12.8 s');
    expect(formatRankingDuration('65000')).toBe('1 m 05 s');
    expect(formatRankingDuration('3665000')).toBe('1 h 01 m');
  });

  test('formatRankingMetric and formatRankingExactMetric format every board metric kind', () => {
    expect(formatRankingMetric('92.45', 'points', { pointsUnit: 'pts' })).toBe('92.45 pts');
    expect(formatRankingMetric('2500000', 'count', { locale: 'en' })).toBe('2.50 M');
    expect(formatRankingMetric('1234.56', 'currency')).toBe('$1,234.56');
    expect(formatRankingCurrency('1250000.40')).toBe('$1.25 M');
    expect(formatRankingMetric('74.5', 'percent')).toBe('74.5%');
    expect(formatRankingMetric('1120', 'duration')).toBe('1.12 s');

    expect(formatRankingExactMetric('92.45', 'points', 'pts')).toBe('92.45 pts');
    expect(formatRankingExactMetric('2500000', 'count')).toBe('2,500,000');
    expect(formatRankingExactCurrency('1250000.40')).toBe('$1,250,000.40 USD');
    expect(formatRankingExactMetric('74.5', 'percent')).toBe('74.5%');
    expect(formatRankingExactMetric('1120', 'duration')).toBe('1120 ms');
  });

  test('describeRankingWindow handles UTC day, exclusive end window, year, and all', () => {
    expect(describeRankingWindow('all', '2026-01-01', null, '2026')).toBeNull();
    expect(describeRankingWindow('today', '2026-04-12', '2026-04-13', '2026')).toEqual({
      key: 'ranking.table.utc_day',
      params: { day: '04-12' },
    });
    expect(describeRankingWindow('yesterday', '2025-12-31', '2026-01-01', '2026')).toEqual({
      key: 'ranking.table.utc_day',
      params: { day: '2025-12-31' },
    });
    expect(describeRankingWindow('week', '2026-04-06', '2026-04-13', '2026')).toEqual({
      key: 'ranking.table.utc_window',
      params: { start: '04-06', end: '04-12' },
    });
    expect(describeRankingWindow('year', '2026-01-01', '2027-01-01', '2026')).toEqual({
      key: 'ranking.table.utc_year',
      params: { year: '2026' },
    });
  });

  test('describeRankingRollover computes UTC boundaries accurately', () => {
    // 2026-04-15 is a Wednesday (UTC day 3 -> next Monday is 2026-04-20)
    const now = Date.UTC(2026, 3, 15, 22, 30, 0);
    const todayRollover = describeRankingRollover('today', now);
    expect(todayRollover).toEqual({
      atMS: Date.UTC(2026, 3, 16, 0, 0, 0),
      phraseKey: 'ranking.rollover.closes',
      countdown: { key: 'ranking.rollover.hours', params: { h: 1, m: 30 } },
    });

    const weekRollover = describeRankingRollover('week', now);
    expect(weekRollover?.atMS).toBe(Date.UTC(2026, 3, 20, 0, 0, 0));
    expect(weekRollover?.phraseKey).toBe('ranking.rollover.next');
    expect(weekRollover?.countdown).toEqual({
      key: 'ranking.rollover.days',
      params: { d: 4, h: 1 },
    });

    const monthRollover = describeRankingRollover('month', now);
    expect(monthRollover?.atMS).toBe(Date.UTC(2026, 4, 1, 0, 0, 0));

    expect(describeRankingRollover('year', now)).toBeNull();
    expect(describeRankingRollover('all', now)).toBeNull();
  });

  test('computeRankingMetricRatio handles score, BigInt usage, and inverted TTFT', () => {
    expect(computeRankingMetricRatio('85.0', 'overall', '95.0')).toBeCloseTo(0.85, 5);
    expect(computeRankingMetricRatio('500000000000000000', 'usage', '1000000000000000000')).toBeCloseTo(0.5, 3);
    expect(computeRankingMetricRatio('50.00', 'cost', '100.00')).toBeCloseTo(0.5, 3);
    expect(computeRankingMetricRatio('400', 'ttft', '400')).toBe(1);
    expect(computeRankingMetricRatio('800', 'ttft', '400')).toBeCloseTo(0.5, 5);
    expect(computeRankingMetricRatio('40000', 'ttft', '400')).toBe(0.06);
  });

  test('computePreviewModelShares computes normalized bar ratios and percentage shares', () => {
    const items: RankingReportItem[] = [
      {
        model: 'claude-sonnet-4-5',
        total_tokens: '750',
        input_tokens: '500',
        output_tokens: '250',
        cache_read_tokens: '0',
        cache_write_tokens: '0',
        reasoning_tokens: '0',
        request_count: '10',
        success_count: '10',
        ttft_avg_ms: 420,
        ttft_samples: '10',
        latency_avg_ms: 1200,
        latency_samples: '10',
      },
      {
        model: 'gpt-5',
        total_tokens: '250',
        input_tokens: '150',
        output_tokens: '100',
        cache_read_tokens: '0',
        cache_write_tokens: '0',
        reasoning_tokens: '0',
        request_count: '5',
        success_count: '5',
        ttft_avg_ms: null,
        ttft_samples: '0',
        latency_avg_ms: null,
        latency_samples: '0',
      },
    ];
    const shares = computePreviewModelShares(items);
    expect(shares).toHaveLength(2);
    expect(shares[0].barRatio).toBe(1);
    expect(shares[0].sharePercent).toBe('75.0%');
    expect(shares[1].barRatio).toBeCloseTo(0.333, 2);
    expect(shares[1].sharePercent).toBe('25.0%');
  });

  test('filterRankingEntries matches by display_name, client_id, or #rank', () => {
    const entries: RankingLeaderboardEntry[] = [
      { rank: 1, client_id: 'cli_a', display_name: 'Alice', avatar_id: 'cat', metric: '95' },
      { rank: 2, client_id: 'cli_b', display_name: 'Bob', avatar_id: 'fox', metric: '90' },
    ];
    expect(filterRankingEntries(entries, '')).toHaveLength(2);
    expect(filterRankingEntries(entries, 'ali').map((e) => e.client_id)).toEqual(['cli_a']);
    expect(filterRankingEntries(entries, 'cli_b').map((e) => e.client_id)).toEqual(['cli_b']);
    expect(filterRankingEntries(entries, '#2').map((e) => e.client_id)).toEqual(['cli_b']);
  });

  test('parseRankingRpcError decodes structured JSON and falls back cleanly', () => {
    expect(
      parseRankingRpcError(new Error('{"code":"ranking_unavailable","message":"Service offline","retry_after_seconds":15}')),
    ).toEqual({
      code: 'ranking_unavailable',
      message: 'Service offline',
      retryAfterSeconds: 15,
    });
    expect(parseRankingRpcError('plain error text')).toEqual({
      code: 'ranking_error',
      message: 'plain error text',
      retryAfterSeconds: 0,
    });
  });

  test('guards, badges, compact server id, and client brand registry work as expected', () => {
    expect(isRankingBoard('overall')).toBe(true);
    expect(isRankingBoard('cost')).toBe(true);
    expect(isRankingBoard('unknown')).toBe(false);
    expect(isRankingPeriod('month')).toBe(true);
    expect(isRankingPeriod('decade')).toBe(false);
    expect(rankingParticipationTone('active', true)).toBe('success');
    expect(rankingParticipationTone('server_id_mismatch', true)).toBe('warning');
    expect(rankingParticipationTone('auth_invalid', false)).toBe('danger');
    expect(rankingDayTone('synced')).toBe('success');
    expect(rankingDayTone('conflict')).toBe('warning');
    expect(rankingDayTone('error')).toBe('danger');
    expect(formatCompactServerId('1234567890abcdef12345678')).toBe('12345678…12345678');
    expect(normalizeRankingSyncIntervalSeconds(undefined)).toBe(120);
    expect(normalizeRankingSyncIntervalSeconds(10)).toBe(30);
    expect(normalizeRankingSyncIntervalSeconds(45)).toBe(45);
    expect(normalizeRankingSyncIntervalSeconds(100_000)).toBe(86_400);
    expect(splitRankingSyncInterval(45)).toEqual({ value: 45, unit: 'seconds' });
    expect(splitRankingSyncInterval(90)).toEqual({ value: 90, unit: 'seconds' });
    expect(splitRankingSyncInterval(120)).toEqual({ value: 2, unit: 'minutes' });
    expect(splitRankingSyncInterval(3600)).toEqual({ value: 1, unit: 'hours' });
    expect(sliderPosToRankingInterval(0)).toBe(30);
    expect(sliderPosToRankingInterval(1000)).toBe(86_400);
    expect(sliderPosToRankingInterval(rankingIntervalToSliderPos(900))).toBe(900);
    expect(describeRankingSyncInterval(45)).toEqual({
      key: 'ranking.schedule.duration_seconds',
      params: { s: 45 },
    });
    expect(describeRankingSyncInterval(90)).toEqual({
      key: 'ranking.schedule.duration_minutes_seconds',
      params: { m: 1, s: 30 },
    });
    expect(describeRankingSyncInterval(120)).toEqual({
      key: 'ranking.schedule.duration_minutes',
      params: { m: 2 },
    });
    expect(describeRankingSyncInterval(3600)).toEqual({
      key: 'ranking.schedule.duration_hours',
      params: { h: 1 },
    });
    expect(describeRankingSyncInterval(5400)).toEqual({
      key: 'ranking.schedule.duration_hours_minutes',
      params: { h: 1, m: 30 },
    });
    const ecpaClient = resolveRankingClient('easy-cliproxyapi');
    expect(ecpaClient?.name).toBe('EasyCLIProxyAPI');
    expect(resolveRankingClient('ecpa')).toBe(ecpaClient);
    expect(resolveRankingClient('oh-my-cpa')?.name).toBe('Oh-My-CPA');
    expect(resolveRankingClient('keeper')?.name).toBe('Keeper');
    expect(resolveRankingClient('__proto__')).toBeUndefined();
    expect(resolveRankingClient('toString')).toBeUndefined();

    const deduped = resolveRankingClients(['easy-cliproxyapi', 'ecpa', 'oh-my-cpa', 'keeper', 'unknown', 'toString']);
    expect(deduped.map((item) => item.name)).toEqual(['EasyCLIProxyAPI', 'Oh-My-CPA', 'Keeper']);

    const EcpaMark = ecpaClient!.Mark;
    const svgPair = renderToStaticMarkup(
      createElement('div', null, createElement(EcpaMark, { size: 14 }), createElement(EcpaMark, { size: 14 })),
    );
    expect(svgPair).toContain('<svg');
    expect(svgPair).not.toContain('<img');
    const gradientIds = Array.from(svgPair.matchAll(/<linearGradient id="([^"]+)"/g), (match) => match[1]);
    expect(gradientIds).toHaveLength(2);
    expect(new Set(gradientIds).size).toBe(2);
  });

  test('all ranking i18n keys exist and are non-empty across all 6 locales', () => {
    const keys = Object.keys(rankingEn) as (keyof typeof rankingEn)[];
    expect(keys.length).toBeGreaterThan(80);
    for (const locale of supportedLocales) {
      for (const key of keys) {
        const value = translate(locale, key, {
          count: 3,
          day: '04-12',
          start: '04-06',
          end: '04-12',
          year: '2026',
          time: '12:00',
          tokens: '1.2M',
          requests: '42',
          rank: '1',
          rev: '2',
          remote: '5',
          client: 'EasyCLIProxyAPI',
          name: 'Alice',
          countdown: '1h 30m',
          d: 2,
          h: 3,
          m: 15,
          s: 30,
          interval: '2 min',
        });
        expect(value).not.toBe(key);
        expect(value.trim().length).toBeGreaterThan(0);
      }
    }
  });

  test('browser mock runtime handles full ranking lifecycle commands', async () => {
    const running = createBrowserMockRuntime('running');
    const joinedStatus = await running.invoke('get_ranking_status') as RankingStatus;
    expect(joinedStatus.participation_state).toBe('paused');
    expect(joinedStatus.reporting_enabled).toBe(false);
    expect(joinedStatus.sync_interval_seconds).toBe(120);
    expect(joinedStatus.has_credential).toBe(true);

    const runtime = createBrowserMockRuntime('empty');
    const initial = await runtime.invoke('get_ranking_status') as RankingStatus;
    expect(initial.participation_state).toBe('not_joined');
    expect(initial.is_default_service).toBe(true);

    for (const boardId of RANKING_BOARDS) {
      const board = await running.invoke('get_ranking_leaderboard', {
        board: boardId,
        period: 'today',
        refresh: false,
      }) as RankingLeaderboardResponse;
      expect(board.board).toBe(boardId);
      expect(board.entries.length).toBeGreaterThanOrEqual(3);
    }

    const emptyBoard = await runtime.invoke('get_ranking_leaderboard', {
      board: 'overall',
      period: 'today',
      refresh: false,
    }) as RankingLeaderboardResponse;
    expect(emptyBoard.entries).toEqual([]);

    const avatar = await runtime.invoke('get_ranking_avatar', { avatarId: 'fox' }) as { data_url: string };
    expect(typeof avatar.data_url).toBe('string');

    const preview = await running.invoke('get_ranking_preview', { day: 'today' }) as RankingPreviewSnapshot;
    expect(preview.reporting_client).toBe('easy-cliproxyapi');
    expect(preview.items.length).toBeGreaterThan(0);

    const started = await runtime.invoke('start_ranking_registration') as RankingStatus;
    expect(started.participation_state).toBe('pending_oauth');
    expect(started.pending_oauth?.authorize_url).toContain('ranking.router-for.ai');

    const firstPoll = await runtime.invoke('complete_ranking_registration') as RankingCompleteOutcome;
    expect(firstPoll.outcome).toBe('pending');

    const completed = await runtime.invoke('complete_ranking_registration') as RankingCompleteOutcome;
    expect(completed.outcome).toBe('completed');
    expect(completed.status.participation_state).toBe('paused');
    expect(completed.status.reporting_enabled).toBe(false);
    expect(completed.status.has_credential).toBe(true);

    const manualSynced = await runtime.invoke('sync_ranking_now', {}) as RankingSyncResult;
    expect(manualSynced.synced_days.length).toBeGreaterThan(0);
    expect(manualSynced.status.participation_state).toBe('paused');
    expect(manualSynced.status.today.status).toBe('synced');

    const fastInterval = await runtime.invoke('update_ranking_settings', {
      syncIntervalSeconds: 45,
      configRevision: completed.status.config_revision,
    }) as RankingStatus;
    expect(fastInterval.sync_interval_seconds).toBe(45);
    expect(fastInterval.participation_state).toBe('paused');

    const customInterval = await runtime.invoke('update_ranking_settings', {
      syncIntervalSeconds: 900,
      configRevision: fastInterval.config_revision,
    }) as RankingStatus;
    expect(customInterval.sync_interval_seconds).toBe(900);
    expect(customInterval.participation_state).toBe('paused');

    const enabled = await runtime.invoke('update_ranking_settings', {
      reportingEnabled: true,
      configRevision: customInterval.config_revision,
    }) as RankingStatus;
    expect(enabled.participation_state).toBe('active');
    expect(enabled.reporting_enabled).toBe(true);
    expect(enabled.sync_interval_seconds).toBe(900);

    const paused = await runtime.invoke('update_ranking_settings', {
      reportingEnabled: false,
      configRevision: enabled.config_revision,
    }) as RankingStatus;
    expect(paused.participation_state).toBe('paused');
    expect(paused.reporting_enabled).toBe(false);

    const withdrawn = await runtime.invoke('withdraw_ranking') as RankingStatus;
    expect(withdrawn.participation_state).toBe('withdrawn');

    const reset = await runtime.invoke('reset_ranking_local') as RankingStatus;
    expect(reset.participation_state).toBe('not_joined');
    expect(reset.has_credential).toBe(false);
  });
});
