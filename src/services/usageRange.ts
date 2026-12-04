import type { MessageKey } from '../i18n/resources';
import type { UsageQuery } from './usage';
import { usagePreferences } from './usagePreferences';

export type UsageRange = '4h' | '24h' | 'today' | '7d' | '30d' | 'all' | 'custom';

export type UsageRangeSelection = {
  range: UsageRange;
  customStart: string;
  customEnd: string;
};

export const USAGE_RANGE_KEY = 'cpa-gui.usage-records-range.v1';
export const USAGE_CUSTOM_START_KEY = 'cpa-gui.usage-records-custom-start.v1';
export const USAGE_CUSTOM_END_KEY = 'cpa-gui.usage-records-custom-end.v1';

const USAGE_RANGES: readonly UsageRange[] = ['4h', '24h', 'today', '7d', '30d', 'all', 'custom'];

export const DEFAULT_USAGE_RANGE_SELECTION: UsageRangeSelection = {
  range: '24h',
  customStart: '',
  customEnd: '',
};

const USAGE_RANGE_LABEL_KEYS: Record<UsageRange, MessageKey> = {
  '4h': 'usage.range.4h',
  '24h': 'usage.range.24h',
  today: 'usage.range.today',
  '7d': 'usage.range.7d',
  '30d': 'usage.range.30d',
  all: 'usage.range.all',
  custom: 'usage.range.custom',
};

/** 判断偏好键是否属于使用记录时间范围配置 */
export function isUsageRangePreferenceKey(key?: string): boolean {
  return (
    key === undefined
    || key === USAGE_RANGE_KEY
    || key === USAGE_CUSTOM_START_KEY
    || key === USAGE_CUSTOM_END_KEY
  );
}

/** 读取已保存的时间范围类型，缺失或非法时回退至最近 24 小时 */
export function loadUsageRange(): UsageRange {
  try {
    const saved = usagePreferences.getItem(USAGE_RANGE_KEY) as UsageRange | null;
    return saved && USAGE_RANGES.includes(saved) ? saved : '24h';
  } catch {
    return '24h';
  }
}

/** 读取已保存的自定义开始时间（datetime-local 格式字符串） */
export function loadUsageCustomStart(): string {
  try {
    return usagePreferences.getItem(USAGE_CUSTOM_START_KEY) ?? '';
  } catch {
    return '';
  }
}

/** 读取已保存的自定义结束时间（datetime-local 格式字符串） */
export function loadUsageCustomEnd(): string {
  try {
    return usagePreferences.getItem(USAGE_CUSTOM_END_KEY) ?? '';
  } catch {
    return '';
  }
}

/** 读取完整的使用记录时间范围选择（含自定义起止时间） */
export function loadUsageRangeSelection(): UsageRangeSelection {
  return {
    range: loadUsageRange(),
    customStart: loadUsageCustomStart(),
    customEnd: loadUsageCustomEnd(),
  };
}

/** 持久化时间范围类型 */
export function saveUsageRange(range: UsageRange): void {
  try {
    usagePreferences.setItem(USAGE_RANGE_KEY, range);
  } catch {
  }
}

/** 持久化自定义开始时间 */
export function saveUsageCustomStart(value: string): void {
  try {
    usagePreferences.setItem(USAGE_CUSTOM_START_KEY, value);
  } catch {
  }
}

/** 持久化自定义结束时间 */
export function saveUsageCustomEnd(value: string): void {
  try {
    usagePreferences.setItem(USAGE_CUSTOM_END_KEY, value);
  } catch {
  }
}

/** 比较两份时间范围选择是否完全一致 */
export function isSameUsageRangeSelection(
  left: UsageRangeSelection,
  right: UsageRangeSelection,
): boolean {
  return (
    left.range === right.range
    && left.customStart === right.customStart
    && left.customEnd === right.customEnd
  );
}

function parseCustomDate(value: string): Date | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const parsed = new Date(trimmed);
  return Number.isNaN(parsed.getTime()) ? null : parsed;
}

/** 将时间范围选择转换为后端 get_usage_overview / get_usage_events 通用查询条件 */
export function buildUsageRangeQuery(
  selection: UsageRangeSelection,
  nowMs = Date.now(),
): Pick<UsageQuery, 'start' | 'end'> {
  const { range, customStart, customEnd } = selection;
  if (range === 'all') return {};
  if (range === 'custom') {
    const start = parseCustomDate(customStart);
    const end = parseCustomDate(customEnd);
    return {
      start: start ? start.toISOString() : undefined,
      end: end ? end.toISOString() : undefined,
    };
  }
  const now = new Date(nowMs);
  if (range === 'today') {
    const start = new Date(now.getFullYear(), now.getMonth(), now.getDate());
    return { start: start.toISOString(), end: now.toISOString() };
  }
  const hours = range === '4h' ? 4 : range === '24h' ? 24 : range === '7d' ? 24 * 7 : 24 * 30;
  return {
    start: new Date(nowMs - hours * 60 * 60 * 1000).toISOString(),
    end: now.toISOString(),
  };
}

/** 返回预设或自定义时间范围对应的多语言文案键 */
export function usageRangeLabelKey(range: UsageRange): MessageKey {
  return USAGE_RANGE_LABEL_KEYS[range];
}

function isSameCalendarDay(left: Date, right: Date): boolean {
  return (
    left.getFullYear() === right.getFullYear()
    && left.getMonth() === right.getMonth()
    && left.getDate() === right.getDate()
  );
}

function formatDateTime(date: Date, locale: string, includeYear: boolean): string {
  return new Intl.DateTimeFormat(locale, {
    ...(includeYear ? { year: 'numeric' } : {}),
    month: 'numeric',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  }).format(date);
}

function formatTimeOnly(date: Date, locale: string): string {
  return new Intl.DateTimeFormat(locale, {
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  }).format(date);
}

/** 生成首页“运行概览”标题旁显示的周期标签与悬停完整时间提示 */
export function formatUsageRangePeriod(
  selection: UsageRangeSelection,
  t: (key: MessageKey) => string,
  locale: string,
  nowMs = Date.now(),
): { label: string; title?: string } {
  if (selection.range !== 'custom') {
    return { label: t(usageRangeLabelKey(selection.range)) };
  }
  const start = parseCustomDate(selection.customStart);
  const end = parseCustomDate(selection.customEnd);
  if (!start && !end) {
    return { label: t('usage.range.custom') };
  }
  const currentYear = new Date(nowMs).getFullYear();
  const includeYear = (start !== null && start.getFullYear() !== currentYear)
    || (end !== null && end.getFullYear() !== currentYear)
    || (start !== null && end !== null && start.getFullYear() !== end.getFullYear());
  if (start && end) {
    const startText = formatDateTime(start, locale, includeYear);
    const endText = isSameCalendarDay(start, end)
      ? formatTimeOnly(end, locale)
      : formatDateTime(end, locale, includeYear);
    const fullTitle = `${formatDateTime(start, locale, true)} – ${formatDateTime(end, locale, true)}`;
    return { label: `${startText} – ${endText}`, title: fullTitle };
  }
  if (start) {
    return {
      label: `${formatDateTime(start, locale, includeYear)} –`,
      title: `${formatDateTime(start, locale, true)} –`,
    };
  }
  return {
    label: `– ${formatDateTime(end!, locale, includeYear)}`,
    title: `– ${formatDateTime(end!, locale, true)}`,
  };
}
