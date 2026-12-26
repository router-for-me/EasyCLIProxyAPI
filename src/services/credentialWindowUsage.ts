import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { translate, type AppLocale } from '../i18n';
import { getDateTimeFormat } from './intlCache';
import { useQuotaClock } from './quotaTime';
import { selectedTargetRevision } from './remoteCpa';
import { normalizeAuthIndex } from './managementApi';
import { quotaKey, quotaProviderForFile, type AuthFile, type QuotaDisplayProvider, type QuotaRow, type QuotaState } from './quotaService';
import { getUsageOverview, getUsagePricing, type UsageOverview } from './usage';

export type QuotaWindowKind = 'five_hour' | 'daily' | 'weekly' | 'monthly' | 'other';
export type QuotaWindowMode = 'fixed' | 'rolling' | 'non_window';
export type QuotaWindowSemanticGroup = 'standard' | 'model' | 'other';
export type QuotaWindowModelScope = { kind: 'all' } | { kind: 'family'; family: string; label: string };
export type QuotaWindowDefinition = {
  rowIndex: number;
  label: string;
  windowTitle: string;
  groupLabel?: string;
  groupDescription?: string;
  detail?: string;
  kind: QuotaWindowKind;
  semanticGroup: QuotaWindowSemanticGroup;
  windowMode: QuotaWindowMode;
  durationSeconds: number | null;
  cycleStartMs: number | null;
  cycleEndMs: number | null;
  resetAtMs?: number;
  resetText?: string;
  remainingPercent: number | null;
  usedPercent: number | null;
  quotaAvailable?: boolean;
  modelScope: QuotaWindowModelScope;
};
export type WindowUsageMetrics = {
  fromMs: number;
  toMs: number;
  matched: boolean;
  totalRequests: number;
  successCount: number;
  failureCount: number;
  totalTokens: number;
  estimatedCost: number;
  pricedRequests: number;
  successRate: number | null;
};
export type WindowUsageForecast = { requests: number; tokens: number; cost: number; basis: 'quota' | 'previous' };
export type QuotaWindowUsageEntry = {
  definition: QuotaWindowDefinition;
  current: WindowUsageMetrics | null;
  previous: WindowUsageMetrics | null;
  previousPeriod: 'previous' | 'previous_equal_range' | null;
  forecast: WindowUsageForecast | null;
};
export type CredentialHistoryUsageSummary = {
  authIndex: string;
  totalRequests: number;
  successCount: number;
  failureCount: number;
  totalTokens: number;
  estimatedCost: number;
  pricedRequests: number;
  successRate: number | null;
  firstSeenMs: number | null;
  lastSeenMs: number | null;
};

export const FIVE_HOUR_SECONDS = 18_000;
export const DAY_SECONDS = 86_400;
export const WEEK_SECONDS = 604_800;
export const MONTH_SECONDS = 30 * 86_400;

const ALL_LOCALES: readonly AppLocale[] = ['zh-CN', 'en', 'ja', 'ru', 'zh-TW', 'pt-BR', 'tr'];
const CACHE_TTL_MS = 30_000;
const MAX_CONCURRENT_QUERIES = 4;

type PhraseSets = { fiveHour: string[]; daily: string[]; weekly: string[]; monthly: string[]; nonWindow: string[] };
let cachedPhrases: PhraseSets | null = null;
const collectPhrases = (keys: ReadonlyArray<Parameters<typeof translate>[1]>): string[] => {
  const set = new Set<string>();
  for (const loc of ALL_LOCALES) for (const key of keys) {
    const v = translate(loc, key).trim().toLowerCase();
    if (v) set.add(v);
  }
  return [...set];
};
const phrases = (): PhraseSets => cachedPhrases ??= {
  fiveHour: collectPhrases(['quota.service.limit.fiveHours', 'quota.service.window.fiveHour']),
  daily: collectPhrases(['quota.service.daily']),
  weekly: collectPhrases([
    'quota.service.limit.week', 'quota.service.weekly', 'quota.service.window.sevenDay',
    'quota.service.window.sevenDayOAuth', 'quota.service.window.sevenDayOpus',
    'quota.service.window.sevenDaySonnet', 'quota.service.window.sevenDayCowork', 'quota.service.window.sevenDayFable',
  ]),
  monthly: collectPhrases(['quota.service.limit.month', 'quota.service.monthlyIncluded', 'quota.service.kimi.monthlyTotal', 'quota.service.kimi.monthlyCode', 'quota.service.extraUsage']),
  nonWindow: collectPhrases(['quota.service.cloud.label', 'quota.service.prepaidBalance', 'quota.service.onDemand', 'quota.service.xaiPaidAccount', 'quota.service.individualSpendingLimit']),
};

const includesAny = (haystack: string, needles: readonly string[]) => needles.some((n) => n.length > 0 && haystack.includes(n));

function inferDurationAndKind(text: string): { kind: QuotaWindowKind; durationSeconds: number | null } {
  const s = text.trim().toLowerCase();
  if (!s) return { kind: 'other', durationSeconds: null };
  const p = phrases();
  if (includesAny(s, p.nonWindow)) return { kind: 'other', durationSeconds: null };
  if (includesAny(s, p.fiveHour) || /(?:^|[^0-9])5\s*h(?:\b|[^a-z])/i.test(s) || /(?:^|[^0-9])5\s*(?:-\s*)?(?:hours?|小时|小時|時間|ч|horas?)/i.test(s)) {
    return { kind: 'five_hour', durationSeconds: FIVE_HOUR_SECONDS };
  }
  if (includesAny(s, p.daily) || /(?:^|[^0-9])24\s*h(?:\b|[^a-z])/i.test(s) || /\bdaily\b|每日|日限|1\s*(?:-\s*)?(?:day|天|日|дн|dia)/i.test(s)) {
    return { kind: 'daily', durationSeconds: DAY_SECONDS };
  }
  if (includesAny(s, p.weekly) || /(?:^|[^0-9])7\s*d(?:\b|[^a-z])/i.test(s) || /(?:^|[^0-9])7\s*(?:-\s*)?(?:days?|天|日|日間|дн|dias?)/i.test(s) || /week|每?周|每?週|周限|週限|週間|недел|seman/i.test(s)) {
    return { kind: 'weekly', durationSeconds: WEEK_SECONDS };
  }
  if (includesAny(s, p.monthly) || /(?:^|[^0-9])30\s*d(?:\b|[^a-z])/i.test(s) || /month|每?月|月限|月度|月間|месяц|mensal/i.test(s)) {
    return { kind: 'monthly', durationSeconds: MONTH_SECONDS };
  }
  const h = s.match(/(?:^|[^0-9])(\d{1,3})\s*(?:hours?|hr|h|小时|小時|時間|ч)(?:\b|[^a-z])/i);
  if (h) {
    const hours = Number(h[1]);
    if (hours > 0 && hours <= 744) return { kind: hours === 5 ? 'five_hour' : hours === 24 ? 'daily' : 'other', durationSeconds: hours * 3_600 };
  }
  const d = s.match(/(?:^|[^0-9])(\d{1,3})\s*(?:days?|天|日|日間)(?:\b|[^a-z])/i);
  if (d) {
    const days = Number(d[1]);
    if (days > 0 && days <= 366) return { kind: days === 1 ? 'daily' : days === 7 ? 'weekly' : days >= 28 && days <= 31 ? 'monthly' : 'other', durationSeconds: days * DAY_SECONDS };
  }
  return { kind: 'other', durationSeconds: null };
}

const MODEL_FAMILY_KEYWORDS: Record<string, readonly string[]> = {
  gemini: ['gemini'],
  claude: ['claude', 'sonnet', 'opus', 'haiku', 'fable'],
  gpt: ['gpt', 'codex', 'o1', 'o3', 'o4'],
  opus: ['opus'],
  sonnet: ['sonnet'],
  haiku: ['haiku'],
  fable: ['fable'],
  argon: ['argon'],
};

function inferModelScope(row: QuotaRow, provider: QuotaDisplayProvider | null): QuotaWindowModelScope {
  const groupText = (row.groupLabel ?? '').trim();
  if (groupText) {
    const family = /argon/i.test(groupText) ? 'argon'
      : /gemini/i.test(groupText) ? 'gemini'
      : /claude/i.test(groupText) && /gpt|openai|codex/i.test(groupText) ? 'claude-gpt'
      : /claude/i.test(groupText) ? 'claude'
      : /gpt|openai|codex/i.test(groupText) ? 'gpt' : groupText.toLowerCase();
    return { kind: 'family', family, label: groupText };
  }
  if (provider === 'claude') {
    const full = row.label.toLowerCase();
    for (const [family, label] of [['opus', 'Opus'], ['sonnet', 'Sonnet'], ['haiku', 'Haiku'], ['fable', 'Fable']] as const) {
      if (full.includes(family)) return { kind: 'family', family, label };
    }
  }
  return { kind: 'all' };
}

export function matchesModelScope(modelName: string, scope: QuotaWindowModelScope): boolean {
  if (scope.kind === 'all') return true;
  const s = modelName.trim().toLowerCase().split('/').pop() ?? '';
  if (!s) return false;
  if (scope.family === 'claude-gpt') return MODEL_FAMILY_KEYWORDS.claude.some(k => s.includes(k)) || MODEL_FAMILY_KEYWORDS.gpt.some(k => s.includes(k));
  if (scope.family === 'gemini-without-argon') return s.includes('gemini') && !s.includes('argon');
  const keys = MODEL_FAMILY_KEYWORDS[scope.family];
  return keys ? keys.some((k) => s.includes(k)) : s.includes(scope.family);
}

export function inferQuotaWindowDefinition(row: QuotaRow, rowIndex: number, provider: QuotaDisplayProvider | null, nowMs = Date.now()): QuotaWindowDefinition {
  const remainingPercent = row.remainingPercent !== null && Number.isFinite(row.remainingPercent) ? Math.max(0, Math.min(100, row.remainingPercent)) : null;
  const usedPercent = remainingPercent === null ? null : Math.max(0, Math.min(100, 100 - remainingPercent));
  const base = {
    rowIndex, label: row.label, windowTitle: row.windowLabel || row.label,
    groupLabel: row.groupLabel, groupDescription: row.groupDescription, detail: row.detail,
    resetAtMs: row.resetAtMs, resetText: row.reset, remainingPercent, usedPercent, quotaAvailable: row.quotaAvailable,
  };
  if (row.kind === 'cloud-credits' || row.excludeLocalUsage) {
    return { ...base, kind: 'other', semanticGroup: 'other', windowMode: 'non_window', durationSeconds: null, cycleStartMs: null, cycleEndMs: null, modelScope: { kind: 'all' } };
  }
  const inferred = inferDurationAndKind(row.windowLabel || row.label);
  const durationSeconds = row.durationSeconds && Number.isFinite(row.durationSeconds) && row.durationSeconds > 0
    ? row.durationSeconds : inferred.durationSeconds;
  const kind = durationSeconds === FIVE_HOUR_SECONDS ? 'five_hour' : durationSeconds === DAY_SECONDS ? 'daily'
    : durationSeconds === WEEK_SECONDS ? 'weekly'
    : durationSeconds && durationSeconds >= 28 * DAY_SECONDS && durationSeconds <= 31 * DAY_SECONDS ? 'monthly' : 'other';
  const modelScope = inferModelScope(row, provider);
  if (durationSeconds === null || durationSeconds <= 0) {
    return { ...base, kind: 'other', semanticGroup: 'other', windowMode: 'non_window', durationSeconds: null, cycleStartMs: null, cycleEndMs: null, modelScope };
  }
  const durationMs = durationSeconds * 1000;
  const resetAtMs = typeof row.resetAtMs === 'number' && Number.isFinite(row.resetAtMs) ? row.resetAtMs : undefined;
  // A stale quota snapshot must not bring pre-reset usage into the new cycle.
  const expired = resetAtMs !== undefined && resetAtMs <= nowMs;
  const fixed = resetAtMs !== undefined && resetAtMs > nowMs - durationMs && resetAtMs <= nowMs + durationMs;
  const cycleEndMs = fixed && resetAtMs !== undefined ? resetAtMs + (expired ? durationMs : 0) : nowMs;
  return {
    ...base, kind, durationSeconds, resetAtMs, modelScope, usedPercent: expired ? null : usedPercent,
    semanticGroup: modelScope.kind === 'family' ? 'model' : 'standard',
    windowMode: fixed ? 'fixed' : 'rolling',
    cycleStartMs: cycleEndMs - durationMs,
    cycleEndMs,
  };
}

export function buildQuotaWindowRanges(definition: QuotaWindowDefinition, nowMs = Date.now()): {
  current: { fromMs: number; toMs: number } | null;
  previous: { period: 'previous' | 'previous_equal_range'; fromMs: number; toMs: number } | null;
} {
  if (definition.windowMode === 'non_window' || definition.durationSeconds === null || definition.durationSeconds <= 0) {
    return { current: null, previous: null };
  }
  const durMs = definition.durationSeconds * 1000;
  if (definition.windowMode === 'rolling') {
    return {
      current: { fromMs: nowMs - durMs, toMs: nowMs },
      previous: { period: 'previous_equal_range', fromMs: nowMs - 2 * durMs, toMs: nowMs - durMs },
    };
  }
  if (definition.cycleStartMs === null || definition.cycleEndMs === null) return { current: null, previous: null };
  const currentEndMs = Math.min(nowMs, definition.cycleEndMs);
  return {
    current: definition.cycleStartMs < currentEndMs ? { fromMs: definition.cycleStartMs, toMs: currentEndMs } : null,
    previous: { period: 'previous', fromMs: definition.cycleStartMs - durMs, toMs: definition.cycleStartMs },
  };
}

const hasUsage = (m: Pick<WindowUsageMetrics, 'totalRequests' | 'totalTokens' | 'estimatedCost'> | null | undefined) =>
  Boolean(m && (m.totalRequests > 0 || m.totalTokens > 0 || m.estimatedCost > 0));

export function estimateWindowUsage(input: {
  usedPercent: number | null;
  current: Pick<WindowUsageMetrics, 'totalRequests' | 'totalTokens' | 'estimatedCost'> | null;
  previous?: Pick<WindowUsageMetrics, 'totalRequests' | 'totalTokens' | 'estimatedCost'> | null;
}): WindowUsageForecast | null {
  const { usedPercent, current, previous } = input;
  if (current && hasUsage(current) && usedPercent !== null && Number.isFinite(usedPercent) && usedPercent > 0 && usedPercent <= 100) {
    const mult = 100 / usedPercent;
    const forecast: WindowUsageForecast = {
      requests: Math.max(current.totalRequests, Math.round(current.totalRequests * mult)),
      tokens: Math.max(current.totalTokens, Math.round(current.totalTokens * mult)),
      cost: Math.max(current.estimatedCost, Math.round(current.estimatedCost * mult * 100) / 100),
      basis: 'quota',
    };
    if (Number.isFinite(forecast.requests) && Number.isFinite(forecast.tokens) && Number.isFinite(forecast.cost)) return forecast;
  }
  if (previous && hasUsage(previous)) {
    return { requests: previous.totalRequests, tokens: previous.totalTokens, cost: Math.round(previous.estimatedCost * 100) / 100, basis: 'previous' };
  }
  return null;
}

export function formatCompactUsageCount(value: number | null | undefined): string {
  if (typeof value !== 'number' || !Number.isFinite(value)) return '—';
  const abs = Math.abs(value);
  if (abs >= 1_000_000_000) return `${(value / 1_000_000_000).toFixed(1).replace(/\.0$/, '')}B`;
  if (abs >= 1_000_000) return `${(value / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
  if (abs >= 1_000) return `${(value / 1_000).toFixed(1).replace(/\.0$/, '')}K`;
  return String(Math.round(value));
}

export function formatWindowUsd(value: number | null | undefined): string {
  if (typeof value !== 'number' || !Number.isFinite(value)) return '—';
  if (value === 0) return '$0.00';
  return value > 0 && value < 0.01 ? `$${value.toFixed(4)}` : `$${value.toFixed(2)}`;
}

export const formatInlineWindowUsage = (metrics: { cost: number; tokens: number; requests: number; priced?: boolean }): string =>
  metrics.priced !== false || metrics.cost > 0
    ? `${formatWindowUsd(metrics.cost)} / ${formatCompactUsageCount(metrics.tokens)}`
    : `${formatCompactUsageCount(metrics.tokens)} tok`;

const RANGE_DT_OPTS: Intl.DateTimeFormatOptions = { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false };
export function formatWindowTimeRange(fromMs: number | null | undefined, toMs: number | null | undefined, locale: string): string {
  if (!fromMs || !toMs || !Number.isFinite(fromMs) || !Number.isFinite(toMs) || fromMs > toMs) return '—';
  const fmt = getDateTimeFormat(locale, RANGE_DT_OPTS);
  if (fromMs === toMs) return fmt.format(fromMs);
  return `${fmt.format(fromMs)} — ${fmt.format(toMs)}`;
}

/** Shared display model for inline actual/forecast window usage chips in QuotaCard & AuthFileQuotaPanel. */
export function buildWindowUsageDisplay(
  entry: QuotaWindowUsageEntry | undefined,
  locale: string,
  t: (key: Parameters<typeof translate>[1], variables?: Record<string, string | number>) => string,
  formatNumber: (value: number) => string,
) {
  if (!entry || entry.definition.windowMode === 'non_window') return null;
  const current = hasUsage(entry.current) ? entry.current : null;
  const forecast = entry.forecast && (entry.forecast.requests > 0 || entry.forecast.tokens > 0 || entry.forecast.cost > 0) ? entry.forecast : null;
  if (!current && !forecast) return null;
  const priced = Boolean(current && (current.pricedRequests > 0 || current.estimatedCost > 0));
  const forecastPriced = Boolean(forecast && (forecast.cost > 0 || (forecast.basis === 'previous' ? entry.previous?.pricedRequests : priced)));
  const actualLabel = current ? formatInlineWindowUsage({ cost: current.estimatedCost, tokens: current.totalTokens, requests: current.totalRequests, priced }) : null;
  const actualTooltip = current ? t('ui.credQuota.usedInlineTip', {
    range: formatWindowTimeRange(current.fromMs, current.toMs, locale),
    requests: formatNumber(current.totalRequests),
    tokens: formatCompactUsageCount(current.totalTokens),
    cost: priced ? formatWindowUsd(current.estimatedCost) : '—',
  }) : undefined;
  const forecastLabel = forecast ? formatInlineWindowUsage({ cost: forecast.cost, tokens: forecast.tokens, requests: forecast.requests, priced: forecastPriced }) : null;
  const forecastTooltip = forecast ? t('ui.credQuota.forecastInlineTip', {
    requests: formatNumber(forecast.requests),
    tokens: formatCompactUsageCount(forecast.tokens),
    cost: forecastPriced ? formatWindowUsd(forecast.cost) : '—',
  }) : undefined;
  const combinedTooltip = [actualTooltip, forecastLabel ? t('ui.credQuota.estCompact', { value: forecastLabel }) : undefined, forecastTooltip].filter(Boolean).join(' · ') || undefined;
  return { actualLabel, forecastLabel, forecastTooltip, combinedTooltip };
}

// Concurrency-limited query runner and short-lived cache for window usage IPC calls.
let activeQueries = 0;
const pendingQueue: Array<() => void> = [];
function runLimited<T>(task: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const start = () => {
      activeQueries += 1;
      task().then(resolve, reject).finally(() => { activeQueries -= 1; pendingQueue.shift()?.(); });
    };
    if (activeQueries < MAX_CONCURRENT_QUERIES) start();
    else pendingQueue.push(start);
  });
}

type CacheEntry<T> = { expiresAt: number; promise: Promise<T> };
const historyCache = new Map<string, CacheEntry<CredentialHistoryUsageSummary | null>>();
const rangeCache = new Map<string, CacheEntry<WindowUsageMetrics | null>>();
export function clearCredentialWindowUsageCache(): void { historyCache.clear(); rangeCache.clear(); }

export function credentialHistoryBounds({ firstSeenMs, lastSeenMs, timeline }: Pick<UsageOverview, 'firstSeenMs' | 'lastSeenMs' | 'timeline'>): { firstSeenMs: number | null; lastSeenMs: number | null } {
  if (firstSeenMs !== undefined && lastSeenMs !== undefined) return { firstSeenMs, lastSeenMs };
  // Older servers expose only the timeline buckets.
  if (!Array.isArray(timeline) || !timeline.length) return { firstSeenMs: null, lastSeenMs: null };
  const parseBucket = (hour: string, end: boolean): number | null => {
    const m = hour.trim().match(/^(\d{4})-(\d{2})-(\d{2})-(\d{2})(?:-(\d{2}))?$/);
    if (!m) return null;
    const year = Number(m[1]);
    const month = Number(m[2]);
    const day = Number(m[3]);
    const hh = Number(m[4]);
    const hasMinute = m[5] !== undefined;
    const startMinute = hasMinute ? Number(m[5]) : 0;
    if (month < 1 || month > 12 || day < 1 || day > 31 || hh > 23 || startMinute > 59) return null;
    const minute = end ? (hasMinute ? Math.min(59, startMinute + 29) : 59) : startMinute;
    const date = new Date(year, month - 1, day, hh, minute, end ? 59 : 0);
    if (
      date.getFullYear() !== year
      || date.getMonth() !== month - 1
      || date.getDate() !== day
      || date.getHours() !== hh
      || date.getMinutes() !== minute
    ) {
      return null;
    }
    const ms = date.getTime();
    return Number.isFinite(ms) ? ms : null;
  };
  return { firstSeenMs: parseBucket(timeline[0].hour, false), lastSeenMs: parseBucket(timeline[timeline.length - 1].hour, true) };
}

export function loadCredentialHistoryUsage(file: AuthFile, force = false): Promise<CredentialHistoryUsageSummary | null> {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) return Promise.resolve(null);
  const now = Date.now();
  const revision = selectedTargetRevision();
  const key = JSON.stringify([revision, authIndex]);
  for (const [id, entry] of historyCache) if (entry.expiresAt <= now) historyCache.delete(id);
  const cached = historyCache.get(key);
  if (!force && cached && cached.expiresAt > now) return cached.promise;
  const promise = runLimited(async (): Promise<CredentialHistoryUsageSummary | null> => {
    try {
      if (selectedTargetRevision() !== revision) return null;
      const ov = await getUsageOverview({ query: { upstream: `auth:${authIndex}` } });
      if (!ov || typeof ov.totalRequests !== 'number') return null;
      const bounds = credentialHistoryBounds(ov);
      return {
        authIndex, totalRequests: ov.totalRequests, successCount: ov.successCount, failureCount: ov.failureCount,
        totalTokens: ov.totalTokens, estimatedCost: ov.estimatedCost, pricedRequests: ov.pricedRequests,
        successRate: ov.successCount + ov.failureCount > 0 ? ov.successRate : null, ...bounds,
      };
    } catch { return null; }
  });
  historyCache.set(key, { expiresAt: now + CACHE_TTL_MS, promise });
  return promise;
}

function queryWindowRangeUsage(authIndex: string, fromMs: number, toMs: number, scope: QuotaWindowModelScope, byCompletion: boolean, force = false): Promise<WindowUsageMetrics | null> {
  const revision = selectedTargetRevision();
  const key = JSON.stringify([revision, authIndex, fromMs, toMs, byCompletion, scope.kind === 'all' ? null : scope.family]);
  const now = Date.now();
  const cached = rangeCache.get(key);
  if (!force && cached && cached.expiresAt > now) return cached.promise;
  const promise = runLimited(async (): Promise<WindowUsageMetrics | null> => {
    try {
      if (selectedTargetRevision() !== revision) return null;
      const query = { quota_completion_window: byCompletion || undefined, upstream: `auth:${authIndex}`, start: new Date(fromMs).toISOString(), end: new Date(toMs).toISOString() };
      if (scope.kind === 'family') {
        const pricing = await getUsagePricing({ query });
        if (!pricing || !Array.isArray(pricing.rows)) return null;
        let totalRequests = 0, totalTokens = 0, estimatedCost = 0, pricedRequests = 0;
        for (const row of pricing.rows) {
          if (!matchesModelScope(row.model, scope)) continue;
          totalRequests += row.requests;
          totalTokens += row.totalTokens;
          estimatedCost += row.estimatedCost;
          pricedRequests += row.pricedRequests ?? (row.price ? row.requests : 0);
        }
        return {
          fromMs, toMs, matched: totalRequests > 0 || totalTokens > 0 || estimatedCost > 0,
          totalRequests, successCount: 0, failureCount: 0, totalTokens, estimatedCost, pricedRequests,
          successRate: null,
        };
      }
      const ov = await getUsageOverview({ query });
      if (!ov || typeof ov.totalRequests !== 'number') return null;
      return {
        fromMs, toMs, matched: ov.totalRequests > 0 || ov.totalTokens > 0 || ov.estimatedCost > 0,
        totalRequests: ov.totalRequests, successCount: ov.successCount, failureCount: ov.failureCount,
        totalTokens: ov.totalTokens, estimatedCost: ov.estimatedCost, pricedRequests: ov.pricedRequests,
        successRate: ov.successCount + ov.failureCount > 0 ? ov.successRate : null,
      };
    } catch { return null; }
  });
  for (const [id, entry] of rangeCache) if (entry.expiresAt <= now) rangeCache.delete(id);
  rangeCache.set(key, { expiresAt: now + CACHE_TTL_MS, promise });
  return promise;
}

export async function loadCredentialQuotaWindowUsage(
  file: AuthFile,
  quota: QuotaState,
  options: { includePrevious?: boolean; force?: boolean; nowMs?: number } = {},
): Promise<Map<number, QuotaWindowUsageEntry>> {
  const result = new Map<number, QuotaWindowUsageEntry>();
  if (quota.status !== 'success' || !quota.rows.length) return result;
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  const provider = quotaProviderForFile(file);
  const nowMs = (options.nowMs ?? Date.now()) + (quota.serverTimeOffsetMs ?? 0);
  const includePrevious = options.includePrevious ?? false;
  const force = options.force ?? false;

  const separateArgon = quota.rows.some(row => /argon/i.test(row.groupLabel ?? ''));
  const entries = await Promise.all(quota.rows.map(async (row, index): Promise<[number, QuotaWindowUsageEntry]> => {
    const definition = inferQuotaWindowDefinition(row, index, provider, nowMs);
    if (separateArgon && definition.modelScope.kind === 'family' && definition.modelScope.family === 'gemini') {
      definition.modelScope = { ...definition.modelScope, family: 'gemini-without-argon' };
    }
    if (!authIndex || definition.windowMode === 'non_window') {
      return [index, { definition, current: null, previous: null, previousPeriod: null, forecast: null }];
    }
    const ranges = buildQuotaWindowRanges(definition, nowMs);
    const byCompletion = provider === 'codex' && definition.windowMode === 'fixed';
    const needPrevious = includePrevious || (definition.usedPercent ?? 0) <= 0;
    // Standard usage queries include the final millisecond. Completion queries already exclude it.
    const previousEnd = ranges.previous ? ranges.previous.toMs - (byCompletion ? 0 : 1) : null;
    const [current, previous] = await Promise.all([
      ranges.current ? queryWindowRangeUsage(authIndex, ranges.current.fromMs, ranges.current.toMs, definition.modelScope, byCompletion, force) : Promise.resolve(null),
      needPrevious && ranges.previous && previousEnd !== null ? queryWindowRangeUsage(authIndex, ranges.previous.fromMs, previousEnd, definition.modelScope, byCompletion, force) : Promise.resolve(null),
    ]);
    return [index, {
      definition, current, previous, previousPeriod: ranges.previous?.period ?? null,
      forecast: estimateWindowUsage({ usedPercent: definition.usedPercent, current, previous }),
    }];
  }));
  for (const [index, entry] of entries) result.set(index, entry);
  return result;
}

export function useCredentialQuotaUsage(
  files: readonly AuthFile[],
  quotas: Record<string, QuotaState>,
  options: { includeHistory?: boolean } = {},
) {
  const includeHistory = options.includeHistory ?? true;
  const [refreshNonce, setRefreshNonce] = useState(0);
  const refreshUsage = useCallback(() => {
    clearCredentialWindowUsageCache();
    setRefreshNonce((c) => c + 1);
  }, []);
  type Snapshot = {
    signature: string;
    history: CredentialHistoryUsageSummary | null;
    windows?: Map<number, QuotaWindowUsageEntry>;
  };
  const [snapshots, setSnapshots] = useState<Record<string, Snapshot>>({});
  const revision = selectedTargetRevision();
  const clock = useQuotaClock();
  const inputs = useMemo(() => files.map(file => {
    const key = quotaKey(file);
    const q = quotas[key];
    const signature = JSON.stringify([revision, includeHistory, refreshNonce, quotaProviderForFile(file),
      file.success ?? file.successCount, file.failed ?? file.failureCount,
      q?.status, q?.fetchedAt, q?.serverTimeOffsetMs, q?.rows,
      q?.rows.map(row => row.resetAtMs !== undefined && row.resetAtMs <= clock + (q.serverTimeOffsetMs ?? 0))]);
    return { key, file, q, signature };
  }), [files, quotas, revision, includeHistory, refreshNonce, clock]);

  // Track each credential independently so refreshing one row cannot cancel its neighbours.
  const pending = useRef(new Map<string, { signature: string }>());
  useEffect(() => {
    const visible = new Set(inputs.map(input => input.key));
    for (const key of pending.current.keys()) if (!visible.has(key)) pending.current.delete(key);
    for (const { key, file, q, signature } of inputs) {
      if (snapshots[key]?.signature === signature) {
        pending.current.delete(key);
        continue;
      }
      if (pending.current.get(key)?.signature === signature) continue;
      const request = { signature };
      pending.current.set(key, request);
      const force = Boolean(snapshots[key]) || refreshNonce > 0;
      void Promise.all([
        includeHistory ? loadCredentialHistoryUsage(file, force) : null,
        q?.status === 'success' ? loadCredentialQuotaWindowUsage(file, q, { force }) : undefined,
      ]).then(([history, windows]) => {
        if (pending.current.get(key) !== request || selectedTargetRevision() !== revision) return;
        setSnapshots(current => ({ ...current, [key]: { signature, history, windows } }));
      });
    }
  }, [inputs, snapshots, revision, includeHistory, refreshNonce]);
  useEffect(() => () => pending.current.clear(), []);

  const historyByKey: Record<string, CredentialHistoryUsageSummary | null> = {};
  const windowsByKey: Record<string, Map<number, QuotaWindowUsageEntry>> = {};
  for (const { key, signature } of inputs) {
    const snapshot = snapshots[key];
    if (snapshot?.signature !== signature) continue;
    historyByKey[key] = snapshot.history;
    if (snapshot.windows) windowsByKey[key] = snapshot.windows;
  }
  return { historyByKey, windowsByKey, refreshUsage };
}
