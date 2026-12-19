import { formatCachedDate, getDateTimeFormat } from './intlCache';

export type UsageTimelineModel = { key: string; label: string; tokens: number; requests?: number };
export type UsageTimelinePoint = {
  hour: string; requests: number; success: number; failure: number; canceled: number; tokens: number; models?: UsageTimelineModel[];
};
export type TrendBucket = '30m' | 'hour' | '3h' | 'day' | 'week' | 'month' | 'year';
export type PreparedTrendPoint = {
  hour: string; requests: number; success: number; failure: number; canceled: number; tokens: number;
  models: Record<string, number>; start: Date; end: Date;
};
export type PreparedTrendModel = { key: string; label: string; tokens: number; color: string };
export type PreparedTrendSeries = {
  bucket: TrendBucket;
  points: PreparedTrendPoint[];
  totals: { requests: number; tokens: number; failures: number; success: number; canceled: number };
  peak: PreparedTrendPoint | null;
  models: PreparedTrendModel[];
};

const MAX_VISIBLE_MODELS = 6;
const OTHER_MODEL_KEY = '__other__';
const HOUR_MS = 3_600_000;
const MODEL_COLORS = ['#3b82f6', '#10b981', '#8b5cf6', '#f59e0b', '#ec4899', '#06b6d4'];
const TIME_AXIS_STEPS = [
  1 / 60, 2 / 60, 5 / 60, 10 / 60, 15 / 60, 20 / 60, 0.5, 0.75, 1, 2, 3, 4, 6, 8, 12,
  24, 48, 72, 96, 168, 336, 720, 1440, 2160, 2880, 4380, 8760, 17520,
];

const TIME_OPTS: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit' };
const MONTH_DAY_OPTS: Intl.DateTimeFormatOptions = { month: 'numeric', day: 'numeric' };
const FULL_DAY_OPTS: Intl.DateTimeFormatOptions = { year: 'numeric', month: 'numeric', day: 'numeric' };
const YEAR_MONTH_OPTS: Intl.DateTimeFormatOptions = { year: 'numeric', month: 'short' };
const YEAR_OPTS: Intl.DateTimeFormatOptions = { year: 'numeric' };

const pad2 = (n: number) => String(n).padStart(2, '0');
const cloneDate = (date: Date) => new Date(date.getTime());
const parseRangeDate = (value?: string): Date | null => {
  if (!value) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date;
};

export function parseLocalHourKey(value: string): Date | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})-(\d{2})(?:-(\d{2}))?$/.exec(value.trim());
  if (!m) return null;
  const [year, month, day, hour, minute] = [Number(m[1]), Number(m[2]), Number(m[3]), Number(m[4]), m[5] === undefined ? 0 : Number(m[5])];
  if (month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59) return null;
  const date = new Date(year, month - 1, day, hour, minute, 0, 0);
  return date.getFullYear() === year && date.getMonth() === month - 1 && date.getDate() === day
    && date.getHours() === hour && date.getMinutes() === minute ? date : null;
}

export const formatLocalHourKey = (date: Date): string =>
  `${String(date.getFullYear()).padStart(4, '0')}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}-${pad2(date.getHours())}-${pad2(date.getMinutes())}`;

export function startOfBucket(date: Date, bucket: TrendBucket): Date {
  if (bucket === '30m') {
    const elapsedMs = (date.getMinutes() % 30) * 60_000 + date.getSeconds() * 1_000 + date.getMilliseconds();
    return new Date(date.getTime() - elapsedMs);
  }
  if (bucket === 'hour') {
    const elapsedMs = date.getMinutes() * 60_000 + date.getSeconds() * 1_000 + date.getMilliseconds();
    return new Date(date.getTime() - elapsedMs);
  }
  const next = cloneDate(date);
  next.setMinutes(0, 0, 0);
  if (bucket === '3h') { next.setHours(Math.floor(next.getHours() / 3) * 3); return next; }
  next.setHours(0, 0, 0, 0);
  if (bucket === 'day') return next;
  if (bucket === 'week') { const wd = next.getDay(); next.setDate(next.getDate() + (wd === 0 ? -6 : 1 - wd)); return next; }
  next.setDate(1);
  if (bucket === 'month') return next;
  next.setMonth(0, 1);
  return next;
}

export function addBucket(date: Date, bucket: TrendBucket): Date {
  if (bucket === '30m') return new Date(date.getTime() + 30 * 60_000);
  if (bucket === 'hour') return new Date(date.getTime() + HOUR_MS);
  const next = cloneDate(date);
  if (bucket === '3h') next.setHours(next.getHours() + 3);
  else if (bucket === 'day') next.setDate(next.getDate() + 1);
  else if (bucket === 'week') next.setDate(next.getDate() + 7);
  else if (bucket === 'month') next.setMonth(next.getMonth() + 1);
  else next.setFullYear(next.getFullYear() + 1);
  return next;
}

export const endOfBucket = (start: Date, bucket: TrendBucket): Date => addBucket(start, bucket);

export function chooseTrendBucket(start: Date, end: Date): TrendBucket {
  const hours = Math.max(0, end.getTime() - start.getTime()) / HOUR_MS;
  if (hours <= 6) return '30m';
  if (hours <= 48) return 'hour';
  if (hours <= 72) return '3h';
  if (hours <= 24 * 90) return 'day';
  if (hours <= 24 * 366 * 2) return 'week';
  if (hours <= 24 * 366 * 10) return 'month';
  return 'year';
}

const emptyTotals = () => ({ requests: 0, tokens: 0, failures: 0, success: 0, canceled: 0 });
const niceStep = (raw: number) => {
  const mag = 10 ** Math.floor(Math.log10(raw));
  const norm = raw / mag;
  return (norm <= 1 ? 1 : norm <= 2 ? 2 : norm <= 5 ? 5 : 10) * mag;
};

export const niceCeiling = (value: number): number => (!Number.isFinite(value) || value <= 0 ? 1 : niceStep(value));

export function trendAxisTicks(max: number, targetCount = 5): number[] {
  if (!Number.isFinite(max) || max <= 0) return [0, 1];
  const parts = Math.max(2, Math.round(targetCount));
  if (Number.isInteger(max) && max <= parts) return Array.from({ length: max + 1 }, (_, i) => i);
  const step = niceStep(max / parts);
  const ticks: number[] = [];
  for (let v = 0; v < max && ticks.length < 12; v += step) ticks.push(Number.isInteger(v) ? v : Number(v.toFixed(6)));
  if (ticks[ticks.length - 1] !== max) ticks.push(max);
  return ticks;
}

export function trendTimePosition(date: Date, start: Date, end: Date): number {
  const span = end.getTime() - start.getTime();
  return span <= 0 ? 0 : Math.max(0, Math.min(1, (date.getTime() - start.getTime()) / span));
}

export function trendTimeAxisTicks(start: Date, end: Date, width: number, labelWidth = 88): Date[] {
  const span = end.getTime() - start.getTime();
  if (span <= 0) return [start];
  const minStep = (span * labelWidth) / Math.max(labelWidth, width);
  const step = TIME_AXIS_STEPS.map((h) => h * HOUR_MS).find((v) => v >= minStep)
    ?? niceCeiling(minStep / (8760 * HOUR_MS)) * 8760 * HOUR_MS;
  const ticks = [start];
  const monthStep = step >= 720 * HOUR_MS ? Math.max(1, Math.round(step / (730 * HOUR_MS))) : 0;
  let cursor = monthStep ? startOfBucket(start, 'month') : start;
  while (true) {
    cursor = cloneDate(cursor);
    if (monthStep) cursor.setMonth(cursor.getMonth() + monthStep);
    else cursor.setTime(cursor.getTime() + step);
    if (cursor.getTime() > end.getTime() - minStep) break;
    if (cursor.getTime() >= start.getTime() + minStep) ticks.push(cursor);
  }
  ticks.push(end);
  return ticks;
}

export function findTrendPointIndex(points: PreparedTrendPoint[], time: Date): number {
  if (!points.length) return -1;
  const i = points.findIndex((p) => time.getTime() < p.end.getTime());
  return i < 0 ? points.length - 1 : i;
}

export const clampTrendRatio = (value: number): number => (Number.isFinite(value) ? Math.max(0, Math.min(1, value)) : 0);

export function trendPointIndexAtRatio(points: PreparedTrendPoint[], start: Date, end: Date, ratio: number): number {
  if (!points.length) return -1;
  return findTrendPointIndex(points, new Date(start.getTime() + clampTrendRatio(ratio) * Math.max(0, end.getTime() - start.getTime())));
}

export const isClientPointInsideRect = (clientX: number, clientY: number, rect: Pick<DOMRect, 'left' | 'right' | 'top' | 'bottom'>): boolean =>
  clientX >= rect.left && clientX <= rect.right && clientY >= rect.top && clientY <= rect.bottom;

const sameCalendarDay = (a: Date, b: Date) =>
  a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();

export function formatTrendAxisLabel(
  point: Pick<PreparedTrendPoint, 'start'>,
  bucket: TrendBucket,
  locale: string,
  options?: { compactSameDay?: boolean; showTime?: boolean },
): string {
  if (options?.showTime || bucket === '30m' || bucket === 'hour' || bucket === '3h') {
    const time = formatCachedDate(locale, point.start, TIME_OPTS);
    return options?.compactSameDay ? time : `${formatCachedDate(locale, point.start, MONTH_DAY_OPTS)} ${time}`;
  }
  if (bucket === 'day' || bucket === 'week') return formatCachedDate(locale, point.start, MONTH_DAY_OPTS);
  if (bucket === 'month') return formatCachedDate(locale, point.start, YEAR_MONTH_OPTS);
  return formatCachedDate(locale, point.start, YEAR_OPTS);
}

export function formatTrendRangeLabel(point: Pick<PreparedTrendPoint, 'start' | 'end'>, locale: string, bucket: TrendBucket = 'hour'): string {
  const { start, end } = point;
  const complete = start.getTime() === startOfBucket(start, bucket).getTime() && end.getTime() === endOfBucket(start, bucket).getTime();
  if (bucket === 'year' && complete) return formatCachedDate(locale, start, YEAR_OPTS);
  if (bucket === 'month' && complete) return formatCachedDate(locale, start, YEAR_MONTH_OPTS);
  if (bucket === 'day' && complete) {
    return formatCachedDate(locale, start, start.getFullYear() !== new Date().getFullYear() ? FULL_DAY_OPTS : MONTH_DAY_OPTS);
  }
  if (bucket === 'week' && complete) {
    const lastDay = new Date(end.getTime() - 1);
    const fmt = getDateTimeFormat(locale, start.getFullYear() !== lastDay.getFullYear() ? FULL_DAY_OPTS : MONTH_DAY_OPTS);
    return `${fmt.format(start)}-${fmt.format(lastDay)}`;
  }
  const dayPart = formatCachedDate(locale, start, MONTH_DAY_OPTS);
  const startTime = formatCachedDate(locale, start, TIME_OPTS);
  const endTime = formatCachedDate(locale, end, TIME_OPTS);
  return sameCalendarDay(start, end)
    ? `${dayPart} ${startTime}-${endTime}`
    : `${dayPart} ${startTime}-${formatCachedDate(locale, end, MONTH_DAY_OPTS)} ${endTime}`;
}

const addModelTokens = (target: Record<string, number>, key: string, tokens: number) => {
  if (key && tokens > 0) target[key] = (target[key] ?? 0) + tokens;
};

export function buildUsageTrendSeries(
  points: UsageTimelinePoint[],
  range?: { start?: string; end?: string },
  now = new Date(),
): PreparedTrendSeries {
  const labels = new Map<string, string>();
  const rangeStart = parseRangeDate(range?.start);
  const rangeEnd = parseRangeDate(range?.end);
  const parsed = points.flatMap((point) => {
    const start = parseLocalHourKey(point.hour);
    if (!start) return [];
    if (rangeStart && addBucket(start, '30m').getTime() <= rangeStart.getTime()) return [];
    if (rangeEnd && start.getTime() > rangeEnd.getTime()) return [];
    const models: Record<string, number> = {};
    for (const model of point.models ?? []) {
      const key = (model.key || model.label || '').trim() || 'unknown';
      labels.set(key, (model.label || model.key || key).trim() || key);
      addModelTokens(models, key, Math.max(0, model.tokens || 0));
    }
    const tokens = Math.max(0, point.tokens || 0);
    const named = Object.values(models).reduce((s, v) => s + v, 0);
    if (tokens > named) addModelTokens(models, 'unknown', tokens - named);
    if (!Object.keys(models).length && tokens > 0) addModelTokens(models, 'unknown', tokens);
    return [{
      hour: point.hour, requests: Math.max(0, point.requests || 0), success: Math.max(0, point.success || 0),
      failure: Math.max(0, point.failure || 0), canceled: Math.max(0, point.canceled || 0), tokens, models, start,
    }];
  }).sort((a, b) => a.start.getTime() - b.start.getTime());

  const totals = emptyTotals();
  const modelTotals = new Map<string, number>();
  for (const p of parsed) {
    totals.requests += p.requests; totals.tokens += p.tokens; totals.failures += p.failure; totals.success += p.success; totals.canceled += p.canceled;
    for (const [k, tok] of Object.entries(p.models)) modelTotals.set(k, (modelTotals.get(k) ?? 0) + tok);
  }
  if (!parsed.length && !rangeStart) return { bucket: '30m', points: [], totals, peak: null, models: [] };

  const first = parsed[0]?.start ?? rangeStart!;
  const last = parsed[parsed.length - 1]?.start ?? first;
  const spanStart = rangeStart ?? first;
  const spanEnd = rangeEnd ?? (rangeStart ? now : addBucket(last, '30m'));
  if (spanEnd.getTime() <= spanStart.getTime()) return { bucket: '30m', points: [], totals: emptyTotals(), peak: null, models: [] };

  const bucket = chooseTrendBucket(spanStart, spanEnd);
  const seriesStart = startOfBucket(spanStart, bucket);
  const seriesEnd = startOfBucket(new Date(Math.max(spanEnd.getTime() - 1, seriesStart.getTime())), bucket);
  const buckets = new Map<number, PreparedTrendPoint>();
  for (let cursor = cloneDate(seriesStart); cursor.getTime() <= seriesEnd.getTime(); cursor = addBucket(cursor, bucket)) {
    const start = cloneDate(cursor);
    buckets.set(start.getTime(), {
      hour: formatLocalHourKey(start), requests: 0, success: 0, failure: 0, canceled: 0, tokens: 0,
      models: {}, start, end: endOfBucket(start, bucket),
    });
  }
  for (const p of parsed) {
    const time = new Date(Math.max(spanStart.getTime(), Math.min(p.start.getTime(), spanEnd.getTime() - 1)));
    const cur = buckets.get(startOfBucket(time, bucket).getTime())!;
    cur.requests += p.requests; cur.success += p.success; cur.failure += p.failure; cur.canceled += p.canceled; cur.tokens += p.tokens;
    for (const [mk, tok] of Object.entries(p.models)) addModelTokens(cur.models, mk, tok);
  }

  const series = [...buckets.values()].map((p) => ({
    ...p,
    start: new Date(Math.max(p.start.getTime(), spanStart.getTime())),
    end: new Date(Math.min(p.end.getTime(), spanEnd.getTime())),
  }));
  const ranked = [...modelTotals.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  const models: PreparedTrendModel[] = ranked.slice(0, MAX_VISIBLE_MODELS).map(([key, tokens], i) => ({
    key, label: labels.get(key) ?? key, tokens, color: MODEL_COLORS[i % MODEL_COLORS.length],
  }));
  const rest = ranked.slice(MAX_VISIBLE_MODELS);
  if (rest.length) models.push({ key: OTHER_MODEL_KEY, label: OTHER_MODEL_KEY, tokens: rest.reduce((s, [, tok]) => s + tok, 0), color: '#64748b' });
  const peak = series.reduce<PreparedTrendPoint | null>((best, p) => (p.tokens > 0 && (!best || p.tokens > best.tokens) ? p : best), null);
  return { bucket, points: series, totals, peak, models };
}

export function stackModelTokens(
  point: PreparedTrendPoint,
  models: PreparedTrendModel[],
  hiddenKeys: ReadonlySet<string> = new Set(),
): Array<{ key: string; tokens: number; y0: number; y1: number }> {
  const rankedKeys = new Set(models.filter((m) => m.key !== OTHER_MODEL_KEY).map((m) => m.key));
  let cursor = 0;
  return models.filter((m) => !hiddenKeys.has(m.key)).map((m) => {
    const tokens = m.key === OTHER_MODEL_KEY
      ? Object.entries(point.models).reduce((s, [k, v]) => (rankedKeys.has(k) ? s : s + v), 0)
      : point.models[m.key] ?? 0;
    const y0 = cursor;
    cursor += tokens;
    return { key: m.key, tokens, y0, y1: cursor };
  });
}

export const OTHER_TREND_MODEL_KEY = OTHER_MODEL_KEY;
