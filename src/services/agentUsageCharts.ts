import type {
  AgentUsageBucketRow, AgentUsageCalendarRow, AgentUsageHourRow, AgentUsageSource,
  AgentUsageSpeedMetrics, AgentUsageTotals,
} from './agentUsage';

export type AgentUsageMetric = 'totalTokens' | 'costUSD';
export type AgentUsageStackInput = { key: string; label: string; rows: AgentUsageBucketRow[] };
export type AgentUsageStackPoint = { bucket: string; total: number; segments: { key: string; value: number }[] };
export type AgentUsageStack = { keys: string[]; points: AgentUsageStackPoint[]; max: number };
export type AgentUsageCalendarCell = { date: string; value: number };
export type AgentUsageTokenStructureRow = { bucket: string; input: number; output: number; cacheRead: number; cacheCreation: number; cacheHitRate: number };
export type AgentUsageModelRank = AgentUsageSpeedMetrics & { model: string; totalTokens: number; costUSD: number; priced: boolean; sources: string[] };
export type AgentUsageResolvedTps = { tps: number; estimated: boolean; outputTokens: number; durationMs: number };

const OTHER_KEY = '__other__';

export function buildStackedSeries(
  inputs: AgentUsageStackInput[],
  metric: AgentUsageMetric,
  baseBuckets: string[] = [],
  limit = 6,
): AgentUsageStack {
  const ranked = inputs
    .map((input) => ({ input, total: input.rows.reduce((s, r) => s + Math.max(0, r[metric]), 0) }))
    .sort((a, b) => b.total - a.total);
  const kept = new Set(ranked.slice(0, limit).map((e) => e.input.key));
  const keys = ranked.filter((e) => kept.has(e.input.key)).map((e) => e.input.key);
  if (ranked.length > keys.length) keys.push(OTHER_KEY);

  // Single O(rows) pass into bucket -> key -> sum instead of O(buckets * inputs * rows).
  const byBucket = new Map<string, Map<string, number>>();
  for (const b of baseBuckets) byBucket.set(b, new Map());
  for (const input of inputs) {
    const key = kept.has(input.key) ? input.key : OTHER_KEY;
    for (const row of input.rows) {
      let map = byBucket.get(row.bucket);
      if (!map) { map = new Map(); byBucket.set(row.bucket, map); }
      map.set(key, (map.get(key) ?? 0) + Math.max(0, row[metric]));
    }
  }
  const points: AgentUsageStackPoint[] = [...byBucket.keys()].sort().map((bucket) => {
    const merged = byBucket.get(bucket)!;
    const segments = keys.map((key) => ({ key, value: merged.get(key) ?? 0 }));
    return { bucket, total: segments.reduce((s, seg) => s + seg.value, 0), segments };
  });
  return { keys, points, max: points.reduce((m, p) => Math.max(m, p.total), 0) };
}

export function buildCalendarGrid(rows: AgentUsageCalendarRow[], endDate: string, days: number): AgentUsageCalendarCell[][] {
  const byDate = new Map(rows.map((r) => [r.date, r.totalTokens]));
  const end = new Date(`${endDate}T00:00:00Z`);
  if (!Number.isFinite(end.getTime())) return [];
  const start = new Date(end);
  start.setUTCDate(start.getUTCDate() - (days - 1));
  start.setUTCDate(start.getUTCDate() - ((start.getUTCDay() + 6) % 7));
  const weeks: AgentUsageCalendarCell[][] = [];
  for (const cursor = new Date(start); cursor <= end;) {
    const week: AgentUsageCalendarCell[] = [];
    for (let d = 0; d < 7; d += 1) {
      const date = cursor.toISOString().slice(0, 10);
      week.push({ date, value: cursor > end ? 0 : byDate.get(date) ?? 0 });
      cursor.setUTCDate(cursor.getUTCDate() + 1);
    }
    weeks.push(week);
  }
  return weeks;
}

export function calendarSpanDays(firstDate: string, endDate: string, columns: number): number {
  const end = Date.parse(`${endDate}T00:00:00Z`);
  const first = Date.parse(`${firstDate}T00:00:00Z`);
  const history = Number.isFinite(first) && first <= end ? Math.round((end - first) / 86_400_000) + 1 : 1;
  return Math.max(history, Math.max(0, columns - 1) * 7 + ((new Date(end).getUTCDay() + 6) % 7) + 1);
}

export const calendarMinColumns = (firstDate: string, endDate: string, floor = 8, cap = 26): number =>
  Math.min(cap, Math.max(floor, Math.ceil(calendarSpanDays(firstDate, endDate, 0) / 7) + 1));

export const calendarMonthStarts = (grid: AgentUsageCalendarCell[][], endDate: string): (string | null)[] =>
  grid.map((week) => week.find((d) => d.date.endsWith('-01') && d.date <= endDate)?.date ?? null);

export function buildHourGrid(rows: AgentUsageHourRow[]): number[][] {
  const grid = Array.from({ length: 7 }, () => Array<number>(24).fill(0));
  for (const r of rows) {
    grid[Math.min(6, Math.max(0, Math.trunc(r.weekday)))][Math.min(23, Math.max(0, Math.trunc(r.hour)))] += Math.max(0, r.totalTokens);
  }
  return grid;
}

export const buildTokenStructure = (rows: AgentUsageBucketRow[]): AgentUsageTokenStructureRow[] =>
  rows.map((r) => {
    const prompt = r.inputTokens + r.cacheReadTokens + r.cacheCreationTokens;
    return {
      bucket: r.bucket, input: Math.max(0, r.inputTokens), output: Math.max(0, r.outputTokens),
      cacheRead: Math.max(0, r.cacheReadTokens), cacheCreation: Math.max(0, r.cacheCreationTokens),
      cacheHitRate: prompt > 0 ? Math.max(0, r.cacheReadTokens) / prompt : 0,
    };
  });

export function buildModelRanking(sources: AgentUsageSource[]): AgentUsageModelRank[] {
  const models = new Map<string, AgentUsageModelRank>();
  for (const source of sources) {
    for (const row of source.models) {
      if (row.totalTokens <= 0) continue;
      const key = row.model.trim();
      const cur = models.get(key) ?? {
        model: key, totalTokens: 0, costUSD: 0, priced: false, sources: [],
        speedOutputTokens: 0, speedGenerationMs: 0, estSpeedOutputTokens: 0, estSpeedDurationMs: 0,
      };
      cur.totalTokens += Math.max(0, row.totalTokens);
      cur.costUSD += Math.max(0, row.costUSD);
      cur.speedOutputTokens += Math.max(0, row.speedOutputTokens || 0);
      cur.speedGenerationMs += Math.max(0, row.speedGenerationMs || 0);
      cur.estSpeedOutputTokens += Math.max(0, row.estSpeedOutputTokens || 0);
      cur.estSpeedDurationMs += Math.max(0, row.estSpeedDurationMs || 0);
      cur.priced ||= row.priced;
      if (!cur.sources.includes(source.source)) cur.sources.push(source.source);
      models.set(key, cur);
    }
  }
  return [...models.values()].sort((a, b) => b.totalTokens - a.totalTokens || a.model.localeCompare(b.model));
}

export function resolveAgentTps(metrics: Partial<AgentUsageSpeedMetrics> | null | undefined): AgentUsageResolvedTps | null {
  if (!metrics) return null;
  const speedOutputTokens = Number(metrics.speedOutputTokens ?? 0);
  const speedGenerationMs = Number(metrics.speedGenerationMs ?? 0);
  if (Number.isFinite(speedOutputTokens) && Number.isFinite(speedGenerationMs) && speedOutputTokens > 0 && speedGenerationMs > 0) {
    return {
      tps: (speedOutputTokens * 1000) / speedGenerationMs,
      estimated: false,
      outputTokens: speedOutputTokens,
      durationMs: speedGenerationMs,
    };
  }
  const estSpeedOutputTokens = Number(metrics.estSpeedOutputTokens ?? 0);
  const estSpeedDurationMs = Number(metrics.estSpeedDurationMs ?? 0);
  if (Number.isFinite(estSpeedOutputTokens) && Number.isFinite(estSpeedDurationMs) && estSpeedOutputTokens > 0 && estSpeedDurationMs > 0) {
    return {
      tps: (estSpeedOutputTokens * 1000) / estSpeedDurationMs,
      estimated: true,
      outputTokens: estSpeedOutputTokens,
      durationMs: estSpeedDurationMs,
    };
  }
  return null;
}

export function formatAgentTpsNumber(tps: number): string {
  if (!Number.isFinite(tps) || tps <= 0) return '0';
  if (tps >= 0.95) return String(Math.round(tps));
  if (tps < 0.1) return '<0.1';
  return tps.toFixed(1);
}

export const periodChange = (current: number, previous: number): number | null => (previous > 0 ? (current - previous) / previous : null);
export const cacheHitRate = (t: AgentUsageTotals): number => {
  const prompt = t.inputTokens + t.cacheReadTokens + t.cacheCreationTokens;
  return prompt > 0 ? t.cacheReadTokens / prompt : 0;
};
export const peakValue = (values: number[]): number => values.reduce((m, v) => Math.max(m, v), 0);
export const shareOf = (value: number, total: number): number => (total > 0 ? Math.max(0, Math.min(1, value / total)) : 0);

export function sparklinePoints(values: number[], width: number, height: number): string {
  if (!values.length) return '';
  const peak = peakValue(values);
  const step = values.length > 1 ? width / (values.length - 1) : 0;
  return values.map((v, i) => {
    const x = values.length > 1 ? i * step : width / 2;
    const y = peak > 0 ? height - (Math.max(0, v) / peak) * height : height;
    return `${Number(x.toFixed(2))},${Number(y.toFixed(2))}`;
  }).join(' ');
}

export const slotIndexAt = (x: number, left: number, plotWidth: number, count: number): number | null =>
  count <= 0 || plotWidth <= 0 || x < left || x > left + plotWidth ? null : Math.min(count - 1, Math.floor(((x - left) / plotWidth) * count));

export const labelStep = (count: number, plotWidth: number, spacing: number): number =>
  Math.max(1, Math.ceil(count / Math.max(1, Math.floor(plotWidth / Math.max(1, spacing)))));

export function axisLabelWidth(text: string): number {
  let width = 0;
  for (const ch of text) width += ch === '.' || ch === ',' || ch === ' ' ? 3.5 : (ch.codePointAt(0) ?? 0) > 0x7f ? 11.5 : 7;
  return Math.ceil(width);
}

export const axisGutter = (labels: string[], minimum: number, padding: number): number =>
  Math.max(minimum, labels.reduce((m, l) => Math.max(m, axisLabelWidth(l)), 0) + padding);

export function axisScale(max: number): { ceiling: number; step: number } {
  if (!Number.isFinite(max) || max <= 0) return { ceiling: 4, step: 1 };
  const mag = 10 ** Math.floor(Math.log10(max / 4));
  let best = { ceiling: Infinity, step: 1 };
  for (const base of [mag / 10, mag, mag * 10]) {
    for (const factor of [1, 2, 2.5, 5]) {
      const step = base * factor;
      const parts = Math.ceil(max / step - 1e-9);
      if (parts < 3 || parts > 5) continue;
      const ceiling = parts * step;
      if (ceiling < best.ceiling || (ceiling === best.ceiling && step > best.step)) best = { ceiling, step };
    }
  }
  return Number.isFinite(best.ceiling) ? best : { ceiling: max, step: max / 4 };
}

export function heatThresholds(values: number[]): number[] {
  const sorted = values.filter((v) => v > 0).sort((a, b) => a - b);
  return sorted.length ? [0.25, 0.5, 0.75].map((r) => sorted[Math.min(sorted.length - 1, Math.floor(r * sorted.length))]) : [];
}

export const heatLevel = (value: number, thresholds: number[]): number =>
  value > 0 ? 1 + thresholds.filter((t) => value >= t).length : 0;
