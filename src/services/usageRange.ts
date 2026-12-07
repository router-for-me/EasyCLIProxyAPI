import type { MessageKey } from '../i18n/resources';
import { formatCachedDate } from './intlCache';
import type { UsageQuery } from './usage';
import { usagePreferences } from './usagePreferences';

export type UsageRange = '4h' | '24h' | 'today' | '7d' | '30d' | 'all' | 'custom';
export type UsageRangeSelection = { range: UsageRange; customStart: string; customEnd: string };

export const USAGE_RANGE_KEY = 'cpa-gui.usage-records-range.v1';
export const USAGE_CUSTOM_START_KEY = 'cpa-gui.usage-records-custom-start.v1';
export const USAGE_CUSTOM_END_KEY = 'cpa-gui.usage-records-custom-end.v1';
const USAGE_RANGES: readonly UsageRange[] = ['4h', '24h', 'today', '7d', '30d', 'all', 'custom'];
export const DEFAULT_USAGE_RANGE_SELECTION: UsageRangeSelection = { range: '24h', customStart: '', customEnd: '' };

const USAGE_RANGE_LABEL_KEYS: Record<UsageRange, MessageKey> = {
  '4h': 'usage.range.4h',
  '24h': 'usage.range.24h',
  today: 'usage.range.today',
  '7d': 'usage.range.7d',
  '30d': 'usage.range.30d',
  all: 'usage.range.all',
  custom: 'usage.range.custom',
};

const readPref = (key: string, fallback = '') => {
  try { return usagePreferences.getItem(key) ?? fallback; } catch { return fallback; }
};
const writePref = (key: string, value: string) => {
  try { usagePreferences.setItem(key, value); } catch {}
};

export const isUsageRangePreferenceKey = (key?: string): boolean =>
  key === undefined || key === USAGE_RANGE_KEY || key === USAGE_CUSTOM_START_KEY || key === USAGE_CUSTOM_END_KEY;

export const loadUsageRange = (): UsageRange => {
  const saved = readPref(USAGE_RANGE_KEY) as UsageRange;
  return USAGE_RANGES.includes(saved) ? saved : '24h';
};
export const loadUsageCustomStart = (): string => readPref(USAGE_CUSTOM_START_KEY);
export const loadUsageCustomEnd = (): string => readPref(USAGE_CUSTOM_END_KEY);
export const loadUsageRangeSelection = (): UsageRangeSelection => ({
  range: loadUsageRange(),
  customStart: loadUsageCustomStart(),
  customEnd: loadUsageCustomEnd(),
});
export const saveUsageRange = (range: UsageRange): void => writePref(USAGE_RANGE_KEY, range);
export const saveUsageCustomStart = (value: string): void => writePref(USAGE_CUSTOM_START_KEY, value);
export const saveUsageCustomEnd = (value: string): void => writePref(USAGE_CUSTOM_END_KEY, value);

export const isSameUsageRangeSelection = (a: UsageRangeSelection, b: UsageRangeSelection): boolean =>
  a.range === b.range && a.customStart === b.customStart && a.customEnd === b.customEnd;

const parseCustomDate = (value: string): Date | null => {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const parsed = new Date(trimmed);
  return Number.isNaN(parsed.getTime()) ? null : parsed;
};

const HOURS_BY_RANGE: Record<Exclude<UsageRange, 'all' | 'custom' | 'today'>, number> = {
  '4h': 4, '24h': 24, '7d': 24 * 7, '30d': 24 * 30,
};

export function buildUsageRangeQuery(selection: UsageRangeSelection, nowMs = Date.now()): Pick<UsageQuery, 'start' | 'end'> {
  const { range, customStart, customEnd } = selection;
  if (range === 'all') return {};
  if (range === 'custom') {
    const start = parseCustomDate(customStart);
    const end = parseCustomDate(customEnd);
    return { start: start?.toISOString(), end: end?.toISOString() };
  }
  const now = new Date(nowMs);
  if (range === 'today') {
    return { start: new Date(now.getFullYear(), now.getMonth(), now.getDate()).toISOString(), end: now.toISOString() };
  }
  return { start: new Date(nowMs - HOURS_BY_RANGE[range] * 3_600_000).toISOString(), end: now.toISOString() };
}

export const usageRangeLabelKey = (range: UsageRange): MessageKey => USAGE_RANGE_LABEL_KEYS[range];

const DT_WITH_YEAR: Intl.DateTimeFormatOptions = { year: 'numeric', month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' };
const DT_NO_YEAR: Intl.DateTimeFormatOptions = { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' };
const TIME_ONLY: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' };

const formatDateTime = (date: Date, locale: string, includeYear: boolean) =>
  formatCachedDate(locale, date, includeYear ? DT_WITH_YEAR : DT_NO_YEAR);

export function formatUsageRangePeriod(
  selection: UsageRangeSelection,
  t: (key: MessageKey) => string,
  locale: string,
  nowMs = Date.now(),
): { label: string; title?: string } {
  if (selection.range !== 'custom') return { label: t(USAGE_RANGE_LABEL_KEYS[selection.range]) };
  const start = parseCustomDate(selection.customStart);
  const end = parseCustomDate(selection.customEnd);
  if (!start && !end) return { label: t('usage.range.custom') };
  const currentYear = new Date(nowMs).getFullYear();
  const includeYear = (start !== null && start.getFullYear() !== currentYear)
    || (end !== null && end.getFullYear() !== currentYear)
    || (start !== null && end !== null && start.getFullYear() !== end.getFullYear());
  if (start && end) {
    const sameDay = start.getFullYear() === end.getFullYear() && start.getMonth() === end.getMonth() && start.getDate() === end.getDate();
    return {
      label: `${formatDateTime(start, locale, includeYear)} – ${sameDay ? formatCachedDate(locale, end, TIME_ONLY) : formatDateTime(end, locale, includeYear)}`,
      title: `${formatDateTime(start, locale, true)} – ${formatDateTime(end, locale, true)}`,
    };
  }
  return start
    ? { label: `${formatDateTime(start, locale, includeYear)} –`, title: `${formatDateTime(start, locale, true)} –` }
    : { label: `– ${formatDateTime(end!, locale, includeYear)}`, title: `– ${formatDateTime(end!, locale, true)}` };
}
