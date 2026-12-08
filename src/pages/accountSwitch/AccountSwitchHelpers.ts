import type { AppLocale } from '../../i18n';
import { getDateTimeFormat } from '../../services/intlCache';
import type { AccountSummary, ProxyMode, QuotaMetric, SwitchPlatformId } from '../../services/accountSwitch';

export const BRAND_ICON_KEY: Record<SwitchPlatformId, string> = {
  codex: 'codex', claude_code: 'claude', antigravity: 'antigravity', grok: 'grok', kimi: 'kimi',
  github_copilot: 'copilot', windsurf_devin: 'devin', workbuddy: 'workbuddy', workbuddy_ai: 'workbuddy',
  zcode: 'zcode', claude_desktop: 'claude',
};

const MONO_DARK_ICON_PLATFORMS = new Set<SwitchPlatformId>(['github_copilot', 'windsurf_devin', 'grok', 'kimi']);
export const isMonoDarkIcon = (platform: SwitchPlatformId): boolean => MONO_DARK_ICON_PLATFORMS.has(platform);
export const isProxyMode = (mode: ProxyMode): boolean => mode === 'cpa_proxy' || mode === 'custom_proxy';
export const cx = (...parts: Array<string | false | null | undefined>): string => parts.filter(Boolean).join(' ');
export const errorText = (err: unknown): string => (err instanceof Error ? err.message : String(err));
export const toggleListValue = <T,>(prev: T[], value: T): T[] =>
  prev.includes(value) ? prev.filter((item) => item !== value) : [...prev, value];
export const toggleSetValue = <T,>(prev: Set<T>, value: T): Set<T> => {
  const next = new Set(prev);
  if (next.has(value)) next.delete(value);
  else next.add(value);
  return next;
};

export type TranslateFn = (key: string, params?: Record<string, string | number>) => string;
export const normalizeTimestampMs = (ts: number | null | undefined): number | null =>
  typeof ts === 'number' && Number.isFinite(ts) && ts > 0 ? (ts > 1_000_000_000_000 ? ts : ts * 1000) : null;

export function formatLocalizedDuration(remainingMs: number, t: TranslateFn): string {
  if (remainingMs <= 0) return t('accountSwitch.time.resetDone');
  const totalMins = Math.ceil(remainingMs / 60_000);
  if (totalMins < 60) return t('accountSwitch.time.durMinutes', { m: totalMins });
  const hours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (hours < 24) return mins > 0 ? t('accountSwitch.time.durHoursMinutes', { h: hours, m: mins }) : t('accountSwitch.time.durHours', { h: hours });
  const days = Math.floor(hours / 24);
  const remHours = hours % 24;
  return remHours > 0 ? t('accountSwitch.time.durDaysHours', { d: days, h: remHours }) : t('accountSwitch.time.durDays', { d: days });
}

export function formatRelativeTime(tsMs: number | null | undefined, t: TranslateFn): string {
  const ms = normalizeTimestampMs(tsMs);
  if (!ms) return '';
  const mins = Math.floor(Math.max(0, Date.now() - ms) / 60_000);
  if (mins < 1) return t('accountSwitch.time.justNow');
  if (mins < 60) return t('accountSwitch.time.minutesAgo', { m: mins });
  const hours = Math.floor(mins / 60);
  return hours < 24 ? t('accountSwitch.time.hoursAgo', { h: hours }) : t('accountSwitch.time.daysAgo', { d: Math.floor(hours / 24) });
}

export const formatResetCountdown = (resetAtSecs: number | null | undefined, t: TranslateFn): string | null => {
  const resetMs = normalizeTimestampMs(resetAtSecs);
  return resetMs ? formatLocalizedDuration(resetMs - Date.now(), t) : null;
};

const DATE_ONLY_OPTIONS: Intl.DateTimeFormatOptions = { year: 'numeric', month: '2-digit', day: '2-digit' };
const DATE_TIME_OPTIONS: Intl.DateTimeFormatOptions = { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false };
const SHORT_DATE_OPTIONS: Intl.DateTimeFormatOptions = { month: '2-digit', day: '2-digit' };

export function formatAbsoluteDateTime(ts: number | null | undefined, locale: AppLocale, dateOnly = false): string | null {
  const ms = normalizeTimestampMs(ts);
  if (!ms) return null;
  try {
    return getDateTimeFormat(locale, dateOnly ? DATE_ONLY_OPTIONS : DATE_TIME_OPTIONS).format(ms);
  } catch {
    const d = new Date(ms);
    return dateOnly ? d.toISOString().slice(0, 10) : d.toLocaleString();
  }
}

export function formatShortDate(ts: number | null | undefined, locale: AppLocale): string | null {
  const ms = normalizeTimestampMs(ts);
  if (!ms) return null;
  try {
    return getDateTimeFormat(locale, SHORT_DATE_OPTIONS).format(ms);
  } catch {
    return new Date(ms).toISOString().slice(5, 10);
  }
}

const KNOWN_METRIC_ID_KEYS: Record<string, string> = {
  '5h': '5h', weekly: 'weekly', '7d': '7d', '7d_sonnet': '7dSonnet', '7d_opus': '7dOpus',
  daily: 'daily', code_review: 'codeReview', premium_interactions: 'premiumRequests',
  chat: 'chat', completions: 'completions', status: 'sessionStatus', main: 'primary',
};

export function localizeQuotaMetricLabel(metric: QuotaMetric, t: TranslateFn): string {
  const key = KNOWN_METRIC_ID_KEYS[metric.id.trim().toLowerCase()];
  if (key) return t(`accountSwitch.quota.metric.${key}`);
  const label = metric.label.trim();
  const mins = /^(\d+)\s*m\s+window$/i.exec(label);
  if (mins) return t('accountSwitch.quota.metric.minutesWindow', { minutes: mins[1] });
  const win = /^window\s*#(\d+)$/i.exec(label);
  if (win) return t('accountSwitch.quota.metric.windowIndex', { index: win[1] });
  return label || metric.id;
}

export const localizeQuotaMetricDetail = (detail: string | null | undefined, t: TranslateFn): string | null =>
  !detail ? null : detail.trim().toLowerCase() === 'unlimited' ? t('accountSwitch.quota.unlimited') : detail;

export type ExpiryTone = 'ok' | 'soon' | 'expired' | 'muted';
export interface AccountExpiryView {
  kind: 'plan' | 'token' | 'none';
  tone: ExpiryTone;
  label: string;
  compactLabel: string;
  tooltip: string;
  sortMs: number;
  tokenExpired: boolean;
  canManualRefreshToken: boolean;
}

export function describeAccountExpiry(account: AccountSummary, locale: AppLocale, t: TranslateFn): AccountExpiryView {
  const now = Date.now();
  const planMs = normalizeTimestampMs(account.planExpiresAt);
  const tokenMs = normalizeTimestampMs(account.tokenExpiresAt);
  const tokenExpired = Boolean(tokenMs && tokenMs <= now);
  const canManualRefreshToken = tokenExpired && account.hasRefreshToken;
  const make = (
    kind: AccountExpiryView['kind'],
    tone: ExpiryTone,
    label: string,
    compactLabel: string,
    tooltip: string,
    sortMs: number,
  ): AccountExpiryView => ({ kind, tone, label, compactLabel, tooltip, sortMs, tokenExpired, canManualRefreshToken });

  if (planMs) {
    const tokenTip = tokenMs
      ? tokenMs <= now
        ? t(account.hasRefreshToken ? 'accountSwitch.expiry.tokenExpiredAutoTooltip' : 'accountSwitch.expiry.tokenExpiredTooltip')
        : t('accountSwitch.expiry.tokenValidUntil', { time: formatAbsoluteDateTime(tokenMs, locale, false) ?? '' })
      : null;
    const deltaMs = planMs - now;
    const fullDate = formatAbsoluteDateTime(planMs, locale, true) ?? '';
    if (deltaMs <= 0) {
      const label = t('accountSwitch.expiry.planExpired', { date: fullDate });
      return make('plan', 'expired', label, t('accountSwitch.expiry.compactExpired'), tokenTip ? `${label} · ${tokenTip}` : label, planMs);
    }
    const daysLeft = Math.ceil(deltaMs / 86_400_000);
    const remaining = daysLeft <= 1 ? formatLocalizedDuration(deltaMs, t) : t('accountSwitch.time.durDays', { d: daysLeft });
    const label = t('accountSwitch.expiry.planUntil', { date: fullDate, remaining });
    const compact = daysLeft <= 7
      ? t('accountSwitch.expiry.compactDaysLeft', { remaining })
      : t('accountSwitch.expiry.compactDate', { date: formatShortDate(planMs, locale) ?? fullDate });
    return make('plan', daysLeft <= 3 ? 'soon' : 'ok', label, compact, tokenTip ? `${label} · ${tokenTip}` : label, planMs);
  }

  if (tokenMs) {
    const deltaMs = tokenMs - now;
    const absTime = formatAbsoluteDateTime(tokenMs, locale, false) ?? '';
    const auto = account.hasRefreshToken;
    if (deltaMs <= 0) {
      const tip = t(auto ? 'accountSwitch.expiry.tokenExpiredAutoTooltip' : 'accountSwitch.expiry.tokenExpiredTooltip');
      return make(
        'token',
        auto ? 'soon' : 'expired',
        t(auto ? 'accountSwitch.expiry.tokenExpiredAuto' : 'accountSwitch.expiry.tokenExpired'),
        t(auto ? 'accountSwitch.expiry.compactRefreshable' : 'accountSwitch.expiry.compactExpired'),
        absTime ? `${tip} (${absTime})` : tip,
        tokenMs,
      );
    }
    const remaining = formatLocalizedDuration(deltaMs, t);
    return make(
      'token',
      !auto && deltaMs < 3_600_000 ? 'soon' : 'muted',
      t(auto ? 'accountSwitch.expiry.tokenInAuto' : 'accountSwitch.expiry.tokenIn', { remaining }),
      t('accountSwitch.expiry.compactToken', { remaining }),
      t('accountSwitch.expiry.tokenValidUntil', { time: absTime }),
      tokenMs,
    );
  }

  const none = t('accountSwitch.expiry.none');
  return make('none', 'muted', none, '—', none, Number.POSITIVE_INFINITY);
}

export type QuotaTone = 'high' | 'medium' | 'low' | 'critical';
export const quotaTone = (percent: number | null): QuotaTone =>
  percent === null ? 'medium' : percent >= 60 ? 'high' : percent >= 35 ? 'medium' : percent >= 15 ? 'low' : 'critical';

export type TierBadgeVariant = 'plus' | 'pro' | 'max' | 'team' | 'free' | 'default';
const TIER_MATCHERS: ReadonlyArray<readonly [TierBadgeVariant, readonly string[]]> = [
  ['max', ['max', 'ultra']],
  ['plus', ['plus']],
  ['team', ['team', 'enterprise', 'business']],
  ['pro', ['pro']],
  ['free', ['free', 'trial']],
];
export const tierBadgeVariant = (planType: string | null): TierBadgeVariant => {
  const lower = planType?.trim().toLowerCase() ?? '';
  return lower ? (TIER_MATCHERS.find(([, keys]) => keys.some((k) => lower.includes(k)))?.[0] ?? 'default') : 'default';
};

export function averageRemainingQuota(account: AccountSummary): number {
  let sum = 0;
  let count = 0;
  for (const item of account.lastQuota?.metrics ?? []) {
    if (typeof item.remainingPercent === 'number' && Number.isFinite(item.remainingPercent)) {
      sum += item.remainingPercent;
      count += 1;
    }
  }
  return count === 0 ? -1 : sum / count;
}

export const effectiveExpiryMs = (account: AccountSummary): number =>
  normalizeTimestampMs(account.planExpiresAt) ?? normalizeTimestampMs(account.tokenExpiresAt) ?? Number.POSITIVE_INFINITY;

export type AccountSortBy = 'default' | 'quota' | 'expires_at' | 'last_used' | 'label';
export type AccountSortDir = 'desc' | 'asc';

export function sortAccountSummaries(accounts: readonly AccountSummary[], sortBy: AccountSortBy, sortDir: AccountSortDir): AccountSummary[] {
  const sorted = [...accounts];
  if (sortBy === 'default') return sortDir === 'asc' ? sorted.reverse() : sorted;
  const dir = sortDir === 'desc' ? -1 : 1;
  return sorted.sort((l, r) =>
    sortBy === 'quota'
      ? (averageRemainingQuota(l) - averageRemainingQuota(r)) * dir
      : sortBy === 'expires_at'
        ? (() => {
            const a = effectiveExpiryMs(l);
            const b = effectiveExpiryMs(r);
            return a === b ? 0 : (a < b ? -1 : 1) * (sortDir === 'desc' ? 1 : -1);
          })()
        : sortBy === 'last_used'
          ? ((l.lastUsedAt ?? 0) - (r.lastUsedAt ?? 0)) * dir
          : l.label.localeCompare(r.label) * dir,
  );
}

export function pickRecommendedAccount(accounts: readonly AccountSummary[], activeAccountId: string | null): AccountSummary | null {
  let best: AccountSummary | null = null;
  let bestQuota = -Infinity;
  for (const acc of accounts) {
    if (acc.isActive || acc.id === activeAccountId) continue;
    const quota = averageRemainingQuota(acc);
    if (!best || (Math.abs(quota - bestQuota) > 0.01 ? quota > bestQuota : (acc.updatedAt || acc.createdAt) > (best.updatedAt || best.createdAt))) {
      best = acc;
      bestQuota = quota;
    }
  }
  return best;
}
