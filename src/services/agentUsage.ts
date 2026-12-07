import { formatCachedNumber } from './intlCache';
import { isRecord, readNumber, readString } from './managementApi';
import { invoke } from './platform';

export type AgentUsageSpeedMetrics = {
  speedOutputTokens: number; speedGenerationMs: number;
  estSpeedOutputTokens: number; estSpeedDurationMs: number;
};

type TokenBreakdown = AgentUsageSpeedMetrics & {
  inputTokens: number; outputTokens: number; cacheCreationTokens: number; cacheReadTokens: number;
  reasoningTokens: number; totalTokens: number; costUSD: number;
};

export type AgentUsageTotals = TokenBreakdown & { samples: number; days: number };
export type AgentUsageModelRow = TokenBreakdown & {
  model: string; priced: boolean; prompt: number | null; completion: number | null;
  cacheRead: number | null; cacheCreation: number | null; days: number;
};
export type AgentUsageBucketRow = TokenBreakdown & { bucket: string; samples: number };
export type AgentUsageSource = {
  source: string; status: 'ok' | 'empty' | 'error' | 'archived'; archivedAt: string; error: string;
  totals: AgentUsageTotals; models: AgentUsageModelRow[]; series: AgentUsageBucketRow[];
};
export type AgentUsageCalendarRow = { date: string; totalTokens: number; costUSD: number };
export type AgentUsageHourRow = { weekday: number; hour: number; totalTokens: number; samples: number };
export type AgentUsagePeriodTotals = { totalTokens: number; costUSD: number };
export type AgentUsageReport = {
  schemaVersion: number; generatedAt: string; lastSyncAt: string; syncing: boolean;
  bucket: 'hour' | 'day' | 'week' | 'month'; rangeStart: string; rangeEnd: string;
  totals: AgentUsageTotals; previous: AgentUsagePeriodTotals | null;
  sources: AgentUsageSource[]; timeline: AgentUsageBucketRow[]; calendar: AgentUsageCalendarRow[]; hourly: AgentUsageHourRow[];
};
export type AgentUsageSyncResult = { skipped: boolean; changedFiles: number; scannedFiles: number; durationMs: number; lastSyncAt: string };
export type AgentUsageSyncProgress = { source: string; scanned: number; total: number; finished: boolean };
export type AgentUsageStorage = { databaseSizeBytes: number; dailyRows: number; hourlyRows: number; fileRows: number; lastSyncAt: string };

export const AGENT_USAGE_TIME_RANGES = ['today', '7d', '30d', 'all', 'custom'] as const;
export type AgentUsageTimeRange = (typeof AGENT_USAGE_TIME_RANGES)[number];
export const AGENT_USAGE_GRANULARITIES = ['hour', 'day', 'week', 'month'] as const;
export type AgentUsageGranularity = (typeof AGENT_USAGE_GRANULARITIES)[number];
export const AGENT_USAGE_METRICS = ['totalTokens', 'costUSD'] as const;
export type AgentUsageMetric = (typeof AGENT_USAGE_METRICS)[number];
export const AGENT_USAGE_GROUP_BY = ['source', 'model'] as const;
export type AgentUsageGroupBy = (typeof AGENT_USAGE_GROUP_BY)[number];
export const AGENT_USAGE_HOURLY_DAYS = 30;
export const AGENT_USAGE_PRESETS = ['yesterday', 'thisWeek', 'lastWeek', 'thisMonth', 'lastMonth', 'last90Days', 'thisYear', 'lastYear'] as const;
export type AgentUsagePreset = (typeof AGENT_USAGE_PRESETS)[number];
export type AgentUsageDateRange = { start: string; end: string };
export type AgentUsageQuery = {
  range: AgentUsageTimeRange; sources?: string[]; groupBy?: AgentUsageGroupBy;
  granularity?: AgentUsageGranularity | ''; start?: string; end?: string;
};

export const agentUsageDay = (date: Date): string =>
  `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;

export function agentUsagePresetRange(preset: AgentUsagePreset, now: Date): AgentUsageDateRange {
  const [y, m, d] = [now.getFullYear(), now.getMonth(), now.getDate()];
  const day = (offset: number) => new Date(y, m, d + offset);
  const mon = -((now.getDay() + 6) % 7);
  const ranges: Record<AgentUsagePreset, [Date, Date]> = {
    yesterday: [day(-1), day(-1)], thisWeek: [day(mon), day(0)], lastWeek: [day(mon - 7), day(mon - 1)],
    thisMonth: [new Date(y, m, 1), day(0)], lastMonth: [new Date(y, m - 1, 1), new Date(y, m, 0)],
    last90Days: [day(-89), day(0)], thisYear: [new Date(y, 0, 1), day(0)], lastYear: [new Date(y - 1, 0, 1), new Date(y - 1, 11, 31)],
  };
  const [start, end] = ranges[preset];
  return { start: agentUsageDay(start), end: agentUsageDay(end) };
}

export const agentUsageHourAvailable = (range: AgentUsageTimeRange, start: string, now: Date): boolean =>
  range === 'all' ? false : range !== 'custom' || start > agentUsageDay(new Date(now.getFullYear(), now.getMonth(), now.getDate() - AGENT_USAGE_HOURLY_DAYS));

export const rangeGranularity = (current: AgentUsageGranularity | '', hourAvailable: boolean): AgentUsageGranularity | '' =>
  !hourAvailable && current === 'hour' ? 'day' : current;

const tokenValue = (value: unknown, ...keys: string[]): number => {
  const n = readNumber(value, ...keys);
  return n !== null && Number.isFinite(n) && n >= 0 ? Math.floor(n) : 0;
};
const costValue = (value: unknown, ...keys: string[]): number => {
  const n = readNumber(value, ...keys);
  return n !== null && Number.isFinite(n) && n >= 0 ? n : 0;
};
const optionalNumber = (value: unknown): number | null => {
  const n = typeof value === 'number' ? value : readNumber(value);
  return n !== null && Number.isFinite(n) ? n : null;
};

const normalizeTokens = (value: Record<string, unknown>): TokenBreakdown => ({
  inputTokens: tokenValue(value, 'inputTokens'),
  outputTokens: tokenValue(value, 'outputTokens'),
  cacheCreationTokens: tokenValue(value, 'cacheCreationTokens'),
  cacheReadTokens: tokenValue(value, 'cacheReadTokens'),
  reasoningTokens: tokenValue(value, 'reasoningOutputTokens', 'reasoningTokens'),
  totalTokens: tokenValue(value, 'totalTokens'),
  costUSD: costValue(value, 'costUSD'),
  speedOutputTokens: tokenValue(value, 'speedOutputTokens'),
  speedGenerationMs: tokenValue(value, 'speedGenerationMs'),
  estSpeedOutputTokens: tokenValue(value, 'estSpeedOutputTokens'),
  estSpeedDurationMs: tokenValue(value, 'estSpeedDurationMs'),
});

const normalizeTotals = (value: unknown): AgentUsageTotals => {
  if (!isRecord(value)) throw new Error('Invalid Agent usage totals');
  return { ...normalizeTokens(value), samples: tokenValue(value, 'samples'), days: tokenValue(value, 'days') };
};

const normalizeBucket = (value: unknown): AgentUsageBucketRow => {
  if (!isRecord(value)) throw new Error('Invalid Agent usage series row');
  const bucket = readString(value, 'bucket');
  if (!bucket) throw new Error('Agent usage series bucket is missing');
  return { bucket, ...normalizeTokens(value), samples: tokenValue(value, 'samples') };
};

const normalizeModel = (value: unknown): AgentUsageModelRow => {
  if (!isRecord(value)) throw new Error('Invalid Agent usage model row');
  return {
    model: readString(value, 'model'),
    ...normalizeTokens(value),
    priced: value.priced === true,
    prompt: optionalNumber(value.prompt),
    completion: optionalNumber(value.completion),
    cacheRead: optionalNumber(value.cacheRead),
    cacheCreation: optionalNumber(value.cacheCreation),
    days: tokenValue(value, 'days'),
  };
};

const VALID_STATUS = new Set(['ok', 'empty', 'error', 'archived']);
const VALID_BUCKET = new Set(['hour', 'day', 'week', 'month']);

const normalizeSource = (value: unknown): AgentUsageSource => {
  if (!isRecord(value)) throw new Error('Invalid Agent usage source');
  const source = readString(value, 'source');
  if (!source) throw new Error('Agent usage source is missing');
  const status = readString(value, 'status');
  if (!VALID_STATUS.has(status)) throw new Error('Agent usage status is invalid');
  return {
    source, status: status as AgentUsageSource['status'], archivedAt: readString(value, 'archivedAt'), error: readString(value, 'error'),
    totals: normalizeTotals(value.totals),
    models: Array.isArray(value.models) ? value.models.map(normalizeModel) : [],
    series: Array.isArray(value.series) ? value.series.map(normalizeBucket) : [],
  };
};

export function normalizeAgentUsageReport(value: unknown): AgentUsageReport {
  if (!isRecord(value) || !Array.isArray(value.sources) || !Array.isArray(value.timeline)) throw new Error('Invalid Agent usage report');
  const bucket = readString(value, 'bucket');
  if (!VALID_BUCKET.has(bucket)) throw new Error('Agent usage bucket is invalid');
  return {
    schemaVersion: tokenValue(value, 'schemaVersion'),
    generatedAt: readString(value, 'generatedAt'),
    lastSyncAt: readString(value, 'lastSyncAt'),
    syncing: value.syncing === true,
    bucket: bucket as AgentUsageReport['bucket'],
    rangeStart: readString(value, 'rangeStart'),
    rangeEnd: readString(value, 'rangeEnd'),
    totals: normalizeTotals(value.totals),
    previous: isRecord(value.previous) ? { totalTokens: tokenValue(value.previous, 'totalTokens'), costUSD: costValue(value.previous, 'costUSD') } : null,
    sources: value.sources.map(normalizeSource),
    timeline: value.timeline.map(normalizeBucket),
    calendar: Array.isArray(value.calendar)
      ? value.calendar.flatMap((row) => (isRecord(row) && readString(row, 'date')
        ? [{ date: readString(row, 'date'), totalTokens: tokenValue(row, 'totalTokens'), costUSD: costValue(row, 'costUSD') }] : []))
      : [],
    hourly: Array.isArray(value.hourly)
      ? value.hourly.filter(isRecord).map((row) => ({
        weekday: tokenValue(row, 'weekday'), hour: tokenValue(row, 'hour'),
        totalTokens: tokenValue(row, 'totalTokens'), samples: tokenValue(row, 'samples'),
      }))
      : [],
  };
}

const normalizeSyncResult = (v: unknown): AgentUsageSyncResult => {
  if (!isRecord(v)) throw new Error('Invalid Agent usage sync result');
  return { skipped: v.skipped === true, changedFiles: tokenValue(v, 'changedFiles'), scannedFiles: tokenValue(v, 'scannedFiles'), durationMs: tokenValue(v, 'durationMs'), lastSyncAt: readString(v, 'lastSyncAt') };
};
const normalizeStorage = (v: unknown): AgentUsageStorage => {
  if (!isRecord(v)) throw new Error('Invalid Agent usage storage');
  return { databaseSizeBytes: tokenValue(v, 'databaseSizeBytes'), dailyRows: tokenValue(v, 'dailyRows'), hourlyRows: tokenValue(v, 'hourlyRows'), fileRows: tokenValue(v, 'fileRows'), lastSyncAt: readString(v, 'lastSyncAt') };
};

export const getAgentUsage = (query: AgentUsageQuery): Promise<AgentUsageReport> => invoke<unknown>('get_agent_usage', { query }).then(normalizeAgentUsageReport);
export const syncAgentUsage = (): Promise<AgentUsageSyncResult> => invoke<unknown>('sync_agent_usage').then(normalizeSyncResult);
export const getAgentUsageStorage = (): Promise<AgentUsageStorage> => invoke<unknown>('get_agent_usage_storage').then(normalizeStorage);
export const clearAgentUsageHistory = (): Promise<void> => invoke<void>('clear_agent_usage_history');

const INT_OPTS: Intl.NumberFormatOptions = { maximumFractionDigits: 0 };
const COMPACT_OPTS: Intl.NumberFormatOptions = { notation: 'compact', maximumFractionDigits: 1 };

export const formatAgentUsageNumber = (value: number, locale: string): string => formatCachedNumber(locale, Number.isFinite(value) ? value : 0, INT_OPTS);
export const formatAgentUsageCompact = (value: number): string => formatCachedNumber('en-US', Number.isFinite(value) ? value : 0, COMPACT_OPTS);

export function formatAgentUsageBucket(bucket: string, kind: AgentUsageReport['bucket']): string {
  if (kind !== 'hour') return bucket;
  const [date, hour] = bucket.split('T');
  return `${date} ${hour}:00`;
}

export function formatAgentUsageAxisLabel(bucket: string, kind: AgentUsageReport['bucket'], previous?: string): string {
  if (kind !== 'month' && previous && previous.slice(0, 4) !== bucket.slice(0, 4)) return formatAgentUsageBucket(bucket, kind);
  if (kind === 'hour') { const [date, hour] = bucket.split('T'); return `${date.slice(5)} ${hour}:00`; }
  return kind === 'month' ? bucket : bucket.slice(5);
}
