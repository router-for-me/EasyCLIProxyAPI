import type { BadgeTone } from '../components/Badge';

export const RANKING_BOARDS = ['overall', 'usage', 'cost', 'cache', 'success', 'ttft'] as const;
export type RankingBoard = (typeof RANKING_BOARDS)[number];

export const RANKING_PERIODS = ['today', 'yesterday', 'week', 'month', 'year', 'all'] as const;
export type RankingPeriod = (typeof RANKING_PERIODS)[number];

export type RankingParticipationState =
  | 'not_joined'
  | 'pending_oauth'
  | 'active'
  | 'paused'
  | 'withdrawn'
  | 'disabled'
  | 'auth_invalid'
  | 'server_id_mismatch'
  | 'service_url_mismatch';

export type RankingDayStateKind =
  | 'idle'
  | 'pending'
  | 'synced'
  | 'retrying'
  | 'conflict'
  | 'regression_hold'
  | 'expired'
  | 'error';

export interface RankingPendingOAuth {
  authorize_url: string;
  started_at_ms?: number | null;
  expires_at_ms?: number | null;
  is_expired: boolean;
}

export interface RankingDaySyncStatus {
  utc_day: string;
  status: RankingDayStateKind;
  committed_revision: number;
  committed_requests: number;
  committed_tokens: number;
  committed_models: number;
  committed_at_ms?: number | null;
  has_pending: boolean;
  pending_revision?: number | null;
  remote_conflict_revision?: number | null;
  local_requests: number;
  local_tokens: number;
  local_models: number;
  local_source: string;
  pending_inbox_count: number;
  has_ingest_gap: boolean;
  last_attempt_at_ms?: number | null;
  next_retry_at_ms?: number | null;
  consecutive_failures: number;
  last_error_code?: string;
  last_error_message?: string;
}

export interface RankingStatus {
  service_url: string;
  is_default_service: boolean;
  participation_state: RankingParticipationState;
  reporting_enabled: boolean;
  has_credential: boolean;
  client_id?: string;
  display_name?: string;
  avatar_id?: string;
  avatar_url?: string;
  bound_server_id?: string;
  cpa_server_id?: string;
  cpa_server_id_checked: boolean;
  server_id_matched: boolean;
  usage_ingest_active: boolean;
  pending_oauth?: RankingPendingOAuth | null;
  last_sync_at_ms?: number | null;
  last_error_code?: string;
  last_error_message?: string;
  last_error_at_ms?: number | null;
  today: RankingDaySyncStatus;
  yesterday: RankingDaySyncStatus;
  sync_interval_seconds?: number;
  config_revision: number;
}

export interface RankingOverallDetails {
  total_tokens: string;
  request_count: string;
  success_rate: string;
  cache_read_rate: string | null;
  ttft_mean_ms: string | null;
  latency_mean_ms: string | null;
}

export interface RankingLeaderboardEntry {
  rank: number;
  client_id: string;
  display_name: string;
  avatar_id: string;
  avatar_url?: string | null;
  reporting_clients?: string[];
  metric: string;
  details?: RankingOverallDetails | null;
}

export interface RankingLeaderboardResponse {
  board: RankingBoard;
  period: RankingPeriod;
  start: string;
  end: string | null;
  generated_at: string;
  my_client_id?: string;
  my_entry?: RankingLeaderboardEntry | null;
  entries: RankingLeaderboardEntry[];
  total_entries: number;
}

export interface RankingReportItem {
  model: string;
  total_tokens: string;
  input_tokens: string;
  output_tokens: string;
  cache_read_tokens: string;
  cache_write_tokens: string;
  reasoning_tokens: string;
  request_count: string;
  success_count: string;
  ttft_avg_ms: number | null;
  ttft_samples: string;
  latency_avg_ms: number | null;
  latency_samples: string;
}

export interface RankingPreviewSnapshot {
  utc_day: string;
  schema_version: number;
  reporting_client: string;
  source: string;
  is_detail_retained: boolean;
  pending_inbox_count: number;
  has_ingest_gap: boolean;
  total_requests: number;
  total_tokens: number;
  model_count: number;
  dropped_models?: number;
  items: RankingReportItem[];
}

export type RankingCompleteOutcomeKind =
  | 'pending'
  | 'completed'
  | 'denied'
  | 'expired'
  | 'disabled'
  | 'withdrawn'
  | 'closed'
  | 'seat_limit'
  | 'error';

export interface RankingCompleteOutcome {
  outcome: RankingCompleteOutcomeKind;
  created?: boolean;
  retry_after_seconds?: number;
  error_code?: string;
  error_message?: string;
  status: RankingStatus;
}

export interface RankingSyncResult {
  synced_days: string[];
  skipped_days: string[];
  failed_days: string[];
  status: RankingStatus;
}

export interface RankingRpcError {
  code: string;
  message: string;
  retryAfterSeconds: number;
}

export function parseRankingRpcError(error: unknown): RankingRpcError {
  const raw = error instanceof Error ? error.message : String(error ?? '');
  const trimmed = raw.trim();
  if (trimmed.startsWith('{') && trimmed.endsWith('}')) {
    try {
      const parsed = JSON.parse(trimmed) as {
        code?: unknown;
        message?: unknown;
        retry_after_seconds?: unknown;
      };
      const code = typeof parsed.code === 'string' ? parsed.code : 'ranking_error';
      const message = typeof parsed.message === 'string' && parsed.message.trim()
        ? parsed.message.trim()
        : code;
      const retryAfterSeconds = typeof parsed.retry_after_seconds === 'number' && Number.isFinite(parsed.retry_after_seconds)
        ? parsed.retry_after_seconds
        : 0;
      return { code, message, retryAfterSeconds };
    } catch {
      /* fall through to plain error */
    }
  }
  return {
    code: 'ranking_error',
    message: trimmed || 'Ranking operation failed',
    retryAfterSeconds: 0,
  };
}

export type RankingMetricKind = 'points' | 'count' | 'currency' | 'percent' | 'duration';

export const BOARD_METRIC_KIND: Readonly<Record<RankingBoard, RankingMetricKind>> = {
  usage: 'count',
  cost: 'currency',
  overall: 'points',
  cache: 'percent',
  success: 'points',
  ttft: 'duration',
};

export function isRankingBoard(value: string | null | undefined): value is RankingBoard {
  return value !== null && value !== undefined && (RANKING_BOARDS as readonly string[]).includes(value);
}

export function isRankingPeriod(value: string | null | undefined): value is RankingPeriod {
  return value !== null && value !== undefined && (RANKING_PERIODS as readonly string[]).includes(value);
}

export type RankingWindowLabel =
  | { key: 'ranking.table.utc_day'; params: { day: string } }
  | { key: 'ranking.table.utc_window'; params: { start: string; end: string } }
  | { key: 'ranking.table.utc_year'; params: { year: string } };

const RANKING_DAY_PATTERN = /^\d{4}-\d{2}-\d{2}$/;
const DAY_MS = 86_400_000;

export function describeRankingWindow(
  period: RankingPeriod,
  start: string,
  end: string | null,
  referenceYear: string,
): RankingWindowLabel | null {
  if (period === 'all' || !RANKING_DAY_PATTERN.test(start)) return null;
  const shortDay = (day: string) => (day.slice(0, 4) === referenceYear ? day.slice(5) : day);
  if (period === 'year') return { key: 'ranking.table.utc_year', params: { year: start.slice(0, 4) } };
  if (period === 'today' || period === 'yesterday' || !end || !RANKING_DAY_PATTERN.test(end)) {
    return { key: 'ranking.table.utc_day', params: { day: shortDay(start) } };
  }
  const endMS = Date.parse(`${end}T00:00:00Z`);
  if (!Number.isFinite(endMS)) return null;
  const lastDay = new Date(endMS - DAY_MS).toISOString().slice(0, 10);
  if (lastDay <= start) return { key: 'ranking.table.utc_day', params: { day: shortDay(start) } };
  return { key: 'ranking.table.utc_window', params: { start: shortDay(start), end: shortDay(lastDay) } };
}

export interface RankingRollover {
  atMS: number;
  phraseKey: 'ranking.rollover.closes' | 'ranking.rollover.next';
  countdown:
    | { key: 'ranking.rollover.days'; params: { d: number; h: number } }
    | { key: 'ranking.rollover.hours'; params: { h: number; m: number } }
    | { key: 'ranking.rollover.minutes'; params: { m: number } };
}

export function describeRankingRollover(period: RankingPeriod, nowMS: number): RankingRollover | null {
  const now = new Date(nowMS);
  const year = now.getUTCFullYear();
  const month = now.getUTCMonth();
  const date = now.getUTCDate();
  let atMS: number;
  switch (period) {
    case 'today':
    case 'yesterday':
      atMS = Date.UTC(year, month, date + 1);
      break;
    case 'week':
      atMS = Date.UTC(year, month, date + 7 - ((now.getUTCDay() + 6) % 7));
      break;
    case 'month':
      atMS = Date.UTC(year, month + 1, 1);
      break;
    default:
      return null;
  }
  const minutes = Math.max(1, Math.ceil((atMS - nowMS) / 60_000));
  const d = Math.floor(minutes / 1440);
  const h = Math.floor((minutes % 1440) / 60);
  const m = minutes % 60;
  const countdown: RankingRollover['countdown'] = d > 0
    ? { key: 'ranking.rollover.days', params: { d, h } }
    : h > 0
      ? { key: 'ranking.rollover.hours', params: { h, m } }
      : { key: 'ranking.rollover.minutes', params: { m } };
  return { atMS, phraseKey: period === 'today' ? 'ranking.rollover.closes' : 'ranking.rollover.next', countdown };
}

/**
 * Formats an exact decimal-string int64 counter using BigInt scaling so values
 * above Number.MAX_SAFE_INTEGER never lose precision.
 */
export function formatRankingCount(
  raw: string | null | undefined,
  _locale = 'en',
): string {
  if (raw === null || raw === undefined || raw === '') return '—';
  if (!/^\d+$/.test(raw)) return raw;
  const count = BigInt(raw);

  if (count < 1_000n) return count.toString();

  const units: readonly { base: bigint; suffix: string }[] = [
    { base: 1_000n, suffix: 'K' },
    { base: 1_000_000n, suffix: 'M' },
    { base: 1_000_000_000n, suffix: 'B' },
    { base: 1_000_000_000_000n, suffix: 'T' },
  ];
  let index = 0;
  for (let i = units.length - 1; i >= 0; i--) {
    if (count >= units[i].base) {
      index = i;
      break;
    }
  }
  let scaled = (count * 100n + units[index].base / 2n) / units[index].base;
  if (scaled >= 100_000n && index < units.length - 1) {
    index += 1;
    scaled = (count * 100n + units[index].base / 2n) / units[index].base;
  }
  return `${scaled / 100n}.${String(scaled % 100n).padStart(2, '0')} ${units[index].suffix}`;
}

export function formatRankingExactCount(raw: string | null | undefined): string {
  if (raw === null || raw === undefined || raw === '') return '—';
  if (!/^\d+$/.test(raw)) return raw;
  return BigInt(raw).toLocaleString('en-US');
}

export function parseRankingCurrencyCents(raw: string | null | undefined): bigint | null {
  if (raw === null || raw === undefined) return null;
  const trimmed = raw.trim();
  if (!/^\d+(?:\.\d+)?$/.test(trimmed)) return null;
  const [whole, fraction = ''] = trimmed.split('.');
  const padded = `${fraction}000`;
  let cents = BigInt(whole) * 100n + BigInt(padded.slice(0, 2));
  if (padded[2] >= '5') cents += 1n;
  return cents;
}

export function formatRankingCurrency(raw: string | null | undefined): string {
  if (raw === null || raw === undefined || raw === '') return '—';
  const cents = parseRankingCurrencyCents(raw);
  if (cents === null) return raw;
  const dollars = cents / 100n;
  if (dollars < 1_000_000n) {
    return `$${dollars.toLocaleString('en-US')}.${String(cents % 100n).padStart(2, '0')}`;
  }
  const units: readonly { base: bigint; suffix: string }[] = [
    { base: 100_000_000n, suffix: 'M' },
    { base: 100_000_000_000n, suffix: 'B' },
    { base: 100_000_000_000_000n, suffix: 'T' },
  ];
  let index = 0;
  for (let i = units.length - 1; i >= 0; i--) {
    if (cents >= units[i].base) {
      index = i;
      break;
    }
  }
  let scaled = (cents * 100n + units[index].base / 2n) / units[index].base;
  if (scaled >= 100_000n && index < units.length - 1) {
    index += 1;
    scaled = (cents * 100n + units[index].base / 2n) / units[index].base;
  }
  return `$${scaled / 100n}.${String(scaled % 100n).padStart(2, '0')} ${units[index].suffix}`;
}

export function formatRankingExactCurrency(raw: string | null | undefined): string {
  if (raw === null || raw === undefined || raw === '') return '—';
  const cents = parseRankingCurrencyCents(raw);
  if (cents === null) return raw;
  return `$${(cents / 100n).toLocaleString('en-US')}.${String(cents % 100n).padStart(2, '0')} USD`;
}

export function formatRankingDuration(raw: string | number | null | undefined): string {
  if (raw === null || raw === undefined || raw === '') return '—';
  const text = typeof raw === 'number' ? (Number.isFinite(raw) ? raw.toFixed(2) : '') : raw.trim();
  if (!/^\d+(?:\.\d+)?$/.test(text)) return text || '—';

  const [whole, fraction = ''] = text.split('.');
  const ticks = BigInt(whole) * 100n + BigInt(fraction.padEnd(2, '0').slice(0, 2));
  if (ticks === 0n) return /[1-9]/.test(text) ? '<1 ms' : '0 ms';
  if (ticks < 100n) return '<1 ms';
  if (ticks < 100_000n) {
    const milliseconds = (ticks + 50n) / 100n;
    if (milliseconds < 1_000n) return `${milliseconds} ms`;
  }
  if (ticks < 6_000_000n) {
    const places = ticks < 1_000_000n ? 100n : 10n;
    const step = 100_000n / places;
    const seconds = (ticks + step / 2n) / step;
    if (seconds < 60n * places) {
      const decimal = String(seconds % places)
        .padStart(places === 100n ? 2 : 1, '0')
        .replace(/0+$/, '');
      return `${seconds / places}${decimal ? `.${decimal}` : ''} s`;
    }
  }
  let remaining = ticks / 100_000n;
  if (remaining < 60n) remaining = 60n;
  const units = [
    { size: 86_400n, unit: 'd' },
    { size: 3_600n, unit: 'h' },
    { size: 60n, unit: 'm' },
    { size: 1n, unit: 's' },
  ];
  const parts: string[] = [];
  for (const { size, unit } of units) {
    const amount = remaining / size;
    remaining %= size;
    if (amount > 0n) {
      const num =
        amount >= 1_000_000_000n
          ? Number(amount).toExponential(2)
          : parts.length > 0 && (unit === 'm' || unit === 's')
            ? String(amount).padStart(2, '0')
            : String(amount);
      parts.push(`${num} ${unit}`);
      if (parts.length === 2) break;
    }
  }
  return parts.join(' ');
}

export function formatRankingPercent(raw: string | null | undefined): string {
  if (raw === null || raw === undefined || raw === '') return '—';
  return `${raw}%`;
}

export function formatRankingMetric(
  raw: string | null | undefined,
  kind: RankingMetricKind,
  options: { locale?: string; pointsUnit?: string } = {},
): string {
  if (raw === null || raw === undefined || raw === '') return '—';
  switch (kind) {
    case 'count':
      return formatRankingCount(raw, options.locale);
    case 'currency':
      return formatRankingCurrency(raw);
    case 'duration':
      return formatRankingDuration(raw);
    case 'percent':
      return formatRankingPercent(raw);
    case 'points':
      return options.pointsUnit ? `${raw} ${options.pointsUnit}` : raw;
  }
}

export function formatRankingExactMetric(
  raw: string | null | undefined,
  kind: RankingMetricKind,
  pointsUnit?: string,
): string {
  if (raw === null || raw === undefined || raw === '') return '—';
  switch (kind) {
    case 'count':
      return formatRankingExactCount(raw);
    case 'currency':
      return formatRankingExactCurrency(raw);
    case 'duration':
      return `${raw} ms`;
    case 'percent':
      return `${raw}%`;
    case 'points':
      return pointsUnit ? `${raw} ${pointsUnit}` : raw;
  }
}

export function rankingParticipationTone(
  state: RankingParticipationState,
  reportingEnabled: boolean,
): BadgeTone {
  switch (state) {
    case 'active':
      return reportingEnabled ? 'success' : 'neutral';
    case 'pending_oauth':
      return 'accent';
    case 'paused':
    case 'withdrawn':
    case 'not_joined':
      return 'neutral';
    case 'server_id_mismatch':
    case 'service_url_mismatch':
      return 'warning';
    case 'disabled':
    case 'auth_invalid':
      return 'danger';
  }
}

export function rankingDayTone(status: RankingDayStateKind): BadgeTone {
  switch (status) {
    case 'synced':
      return 'success';
    case 'pending':
      return 'accent';
    case 'retrying':
    case 'conflict':
    case 'regression_hold':
      return 'warning';
    case 'error':
      return 'danger';
    case 'idle':
    case 'expired':
      return 'neutral';
  }
}

export function filterRankingEntries(
  entries: readonly RankingLeaderboardEntry[],
  query: string,
): RankingLeaderboardEntry[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...entries];
  return entries.filter((entry) =>
    entry.display_name.toLowerCase().includes(needle)
    || entry.client_id === needle
    || `#${entry.rank}` === needle,
  );
}

function clampUnit(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 0;
  if (value >= 1) return 1;
  return value;
}

export function computeRankingMetricRatio(
  entryMetric: string | null | undefined,
  board: RankingBoard,
  leaderMetric: string | null | undefined,
): number {
  if (!entryMetric) return 0;
  if (board === 'overall' || board === 'cache' || board === 'success') {
    const val = Number.parseFloat(entryMetric);
    return clampUnit(val / 100);
  }
  if (board === 'usage') {
    if (!/^\d+$/.test(entryMetric) || !leaderMetric || !/^\d+$/.test(leaderMetric)) return 0;
    const val = BigInt(entryMetric);
    const max = BigInt(leaderMetric);
    if (val <= 0n || max <= 0n) return 0;
    if (val >= max) return 1;
    return clampUnit(Number((val * 1000n) / max) / 1000);
  }
  if (board === 'cost') {
    const val = parseRankingCurrencyCents(entryMetric);
    const max = parseRankingCurrencyCents(leaderMetric);
    if (val === null || max === null || val <= 0n || max <= 0n) return 0;
    if (val >= max) return 1;
    return clampUnit(Number((val * 1000n) / max) / 1000);
  }
  const valMs = Number.parseFloat(entryMetric);
  const leaderMs = leaderMetric ? Number.parseFloat(leaderMetric) : Number.NaN;
  if (!Number.isFinite(valMs) || valMs < 0) return 0;
  if (valMs === 0) return 1;
  if (!Number.isFinite(leaderMs) || leaderMs < 0) return 1;
  if (valMs <= leaderMs) return 1;
  return Math.max(0.06, clampUnit(leaderMs / valMs));
}

export interface PreviewModelShare {
  item: RankingReportItem;
  barRatio: number;
  sharePercent: string;
}

export function computePreviewModelShares(
  items: readonly RankingReportItem[],
): PreviewModelShare[] {
  let total = 0n;
  let maxTokens = 0n;
  const parsed = items.map((item) => {
    const tokens = /^\d+$/.test(item.total_tokens) ? BigInt(item.total_tokens) : 0n;
    total += tokens;
    if (tokens > maxTokens) maxTokens = tokens;
    return { item, tokens };
  });
  return parsed.map(({ item, tokens }) => {
    const barRatio = maxTokens > 0n && tokens > 0n
      ? Math.max(0.03, clampUnit(Number((tokens * 1000n) / maxTokens) / 1000))
      : 0;
    let sharePercent = '0%';
    if (total > 0n && tokens > 0n) {
      const tenths = Number((tokens * 1000n + total / 2n) / total);
      sharePercent = tenths < 1 ? '<0.1%' : `${(tenths / 10).toFixed(1)}%`;
    }
    return { item, barRatio, sharePercent };
  });
}

export function formatCompactServerId(serverId: string): string {
  const trimmed = serverId.trim();
  if (trimmed.length <= 18) return trimmed;
  return `${trimmed.slice(0, 8)}\u2026${trimmed.slice(-8)}`;
}

export const DEFAULT_RANKING_SYNC_INTERVAL_SECONDS = 120;
export const MIN_RANKING_SYNC_INTERVAL_SECONDS = 30;
export const MAX_RANKING_SYNC_INTERVAL_SECONDS = 86_400;
export const RANKING_INTERVAL_SLIDER_MAX = 1000;

export type RankingSyncIntervalUnit = 'seconds' | 'minutes' | 'hours';

export const RANKING_INTERVAL_UNITS: readonly RankingSyncIntervalUnit[] = ['seconds', 'minutes', 'hours'];

export const RANKING_INTERVAL_UNIT_MULTIPLIER: Readonly<Record<RankingSyncIntervalUnit, number>> = {
  seconds: 1,
  minutes: 60,
  hours: 3600,
};

export const RANKING_INTERVAL_UNIT_BOUNDS: Readonly<
  Record<RankingSyncIntervalUnit, { min: number; max: number; step: number }>
> = {
  seconds: { min: 30, max: 86_400, step: 5 },
  minutes: { min: 1, max: 1440, step: 1 },
  hours: { min: 1, max: 24, step: 1 },
};

export function normalizeRankingSyncIntervalSeconds(seconds?: number | null): number {
  if (typeof seconds !== 'number' || !Number.isFinite(seconds) || seconds <= 0) {
    return DEFAULT_RANKING_SYNC_INTERVAL_SECONDS;
  }
  return Math.min(
    MAX_RANKING_SYNC_INTERVAL_SECONDS,
    Math.max(MIN_RANKING_SYNC_INTERVAL_SECONDS, Math.round(seconds)),
  );
}

export function splitRankingSyncInterval(
  seconds?: number | null,
): { value: number; unit: RankingSyncIntervalUnit } {
  const secs = normalizeRankingSyncIntervalSeconds(seconds);
  if (secs >= 3600 && secs % 3600 === 0) {
    return { value: secs / 3600, unit: 'hours' };
  }
  if (secs >= 60 && secs % 60 === 0) {
    return { value: secs / 60, unit: 'minutes' };
  }
  return { value: secs, unit: 'seconds' };
}

export function rankingIntervalToSliderPos(seconds?: number | null): number {
  const secs = normalizeRankingSyncIntervalSeconds(seconds);
  const ratio = Math.log(secs / MIN_RANKING_SYNC_INTERVAL_SECONDS)
    / Math.log(MAX_RANKING_SYNC_INTERVAL_SECONDS / MIN_RANKING_SYNC_INTERVAL_SECONDS);
  return Math.max(0, Math.min(RANKING_INTERVAL_SLIDER_MAX, Math.round(ratio * RANKING_INTERVAL_SLIDER_MAX)));
}

export function sliderPosToRankingInterval(pos: number): number {
  const clamped = Math.max(0, Math.min(RANKING_INTERVAL_SLIDER_MAX, pos));
  const ratio = clamped / RANKING_INTERVAL_SLIDER_MAX;
  const raw = MIN_RANKING_SYNC_INTERVAL_SECONDS
    * Math.pow(MAX_RANKING_SYNC_INTERVAL_SECONDS / MIN_RANKING_SYNC_INTERVAL_SECONDS, ratio);
  let snapped: number;
  if (raw < 60) {
    snapped = Math.round(raw / 5) * 5;
  } else if (raw < 600) {
    snapped = Math.round(raw / 60) * 60;
  } else if (raw < 3600) {
    snapped = Math.round(raw / 300) * 300;
  } else {
    snapped = Math.round(raw / 3600) * 3600;
  }
  return normalizeRankingSyncIntervalSeconds(snapped);
}

export type RankingSyncIntervalLabel =
  | { key: 'ranking.schedule.duration_seconds'; params: { s: number } }
  | { key: 'ranking.schedule.duration_minutes'; params: { m: number } }
  | { key: 'ranking.schedule.duration_minutes_seconds'; params: { m: number; s: number } }
  | { key: 'ranking.schedule.duration_hours'; params: { h: number } }
  | { key: 'ranking.schedule.duration_hours_minutes'; params: { h: number; m: number } };

export function describeRankingSyncInterval(seconds?: number | null): RankingSyncIntervalLabel {
  const secs = normalizeRankingSyncIntervalSeconds(seconds);
  if (secs < 60) {
    return { key: 'ranking.schedule.duration_seconds', params: { s: secs } };
  }
  if (secs < 3600) {
    const m = Math.floor(secs / 60);
    const s = secs % 60;
    if (s === 0) {
      return { key: 'ranking.schedule.duration_minutes', params: { m } };
    }
    return { key: 'ranking.schedule.duration_minutes_seconds', params: { m, s } };
  }
  const totalMinutes = Math.round(secs / 60);
  const h = Math.floor(totalMinutes / 60);
  const m = totalMinutes % 60;
  if (m === 0) {
    return { key: 'ranking.schedule.duration_hours', params: { h } };
  }
  return { key: 'ranking.schedule.duration_hours_minutes', params: { h, m } };
}

export function formatLocalMonthDayTime(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatLocalHourMinute(iso: string): string {
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return '';
  const d = new Date(parsed);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function formatUtcMonthDayTime(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}`;
}

export function formatLocalTimeZoneOffset(ms: number): string {
  const offsetMin = -new Date(ms).getTimezoneOffset();
  const sign = offsetMin >= 0 ? '+' : '-';
  const abs = Math.abs(offsetMin);
  const h = Math.floor(abs / 60);
  const m = abs % 60;
  return m === 0 ? `UTC${sign}${h}` : `UTC${sign}${h}:${String(m).padStart(2, '0')}`;
}
