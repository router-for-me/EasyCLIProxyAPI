import { antigravityWindow, antigravityBucketLabel, antigravityGroupLabel, antigravityDescription } from './antigravityQuotaLabels';
import { captureQuotaCacheGeneration, getQuotaCacheSnapshot } from './quotaCache';
import { readClaudeResetGrants, type AnthropicResetGrantStatus } from './claudeResetGrants';
import { selectResetGrant } from './selectClaudeResetGrant';
import { resetGrantOperations, RETRY_WINDOW_MS } from './claudeResetOperations';
import { buildXaiBillingSummary, mergeXaiBillingSummaries, type XaiBillingConfig } from './xaiBilling';
import { apiCallErrorMessage, isRecord, managementApi, normalizeAuthIndex, readString } from './managementApi';
import { selectedTargetRevision } from './remoteCpa';
import { authFileName, resetAuthFileCooldown } from './authFiles';
import { credentialQuotaPlugin, supportsPluginCredentialQuota, loadPluginCredentialQuota } from './pluginCredentialQuota';
import { DEVIN_QUOTA_DATA, DEVIN_QUOTA_HEADERS, DEVIN_QUOTA_URL, readDevinQuota } from './devinQuota';
import { antigravityProjectFor, codexOrganizationIdFor, isPaidXaiFile } from './quotaMetadata';
import {
  CODEX_ACCOUNTS_CHECK_PATH,
  CODEX_SUBSCRIPTION_PATH,
  codexAccountsCheckUrl,
  codexSubscriptionHeaders,
  codexSubscriptionsUrl,
  isFreeWithoutActiveSubscription,
  parseCodexSubscriptionSnapshot,
  resolveCodexMetadata,
  resolveCodexSubscriptionStatus,
  type CodexSubscriptionSnapshot,
} from './codexSubscription';
import { quotaResetFor, quotaResetInstant } from './quotaTime';
import { parseKimiPlanName, parseKimiQuotaUrl } from './kimiQuota';
import { parseCopilotQuotaPayload, type CopilotQuotaData } from './copilotQuota';
import { parseMetaQuotaPayload, type MetaQuotaData } from './metaQuota';
import { isZaiResponsesBaseUrl } from './zaiCodingPlan';
import { callZaiQuota, isZaiProviderAlias, zaiMonitorOrigin, zaiQuotaRows } from './zaiQuota';
import { formatCachedDate, formatCachedNumber } from './intlCache';
import { getCurrentLocale, translate, type AppLocale } from '../i18n';

const quotaText = (key: Parameters<typeof translate>[1], variables?: Parameters<typeof translate>[2]) =>
  translate(getCurrentLocale(), key, variables);

export type AuthFile = Record<string, unknown>;
export type QuotaProvider = 'claude' | 'codex' | 'kimi' | 'xai' | 'antigravity' | 'devin' | 'copilot' | 'meta' | 'zai';
export type QuotaDisplayProvider = QuotaProvider | 'plugin';
export type QuotaStatus = 'idle' | 'loading' | 'success' | 'error';
export type QuotaRow = {
  kind?: 'cloud-credits' | 'group-description';
  durationSeconds?: number;
  // Some upstream meters cannot be attributed from per-request usage records.
  excludeLocalUsage?: boolean;
  label: string;
  remainingPercent: number | null;
  quotaAvailable?: boolean;
  groupLabel?: string;
  groupDescription?: string;
  windowLabel?: string;
  reset?: string;
  resetAtMs?: number;
  detail?: string;
  preserveDetail?: boolean;
};
export type CodexResetCredit = { id: string; grantedAt?: string; expiresAt?: string };
export type CodexResetCreditDetails = {
  availableCount?: number;
  applicableAvailableCount?: number;
  earliestExpiry?: string;
  expiries?: string[];
  credits?: CodexResetCredit[];
  creditsObserved?: boolean;
};
export type QuotaState = {
  status: QuotaStatus;
  rows: QuotaRow[];
  error?: string;
  errorStatus?: number;
  failedAtMs?: number;
  plan?: string;
  creditBalance?: string;
  creditsUnlimited?: boolean;
  claudeResetGrants?: AnthropicResetGrantStatus;
  resetCredits?: number;
  resetCreditsApplicable?: number;
  resetCreditsError?: string;
  resetCreditsEarliestExpiry?: string;
  resetCreditExpiries?: string[];
  resetCreditItems?: CodexResetCredit[];
  subscriptionActiveUntil?: string;
  subscriptionSyncedAt?: number;
  subscriptionConfirmedFree?: boolean;
  codexAccountId?: string;
  serverTimeOffsetMs?: number;
  fetchedAt?: number;
  pendingAction?: 'reset';
  actionResult?: { action: 'reset'; status: 'success' | 'refresh-error' | 'cooldown-error' | 'error'; error?: string };
};

export const idleQuota = (): QuotaState => ({ status: 'idle', rows: [] });
export const fileName = authFileName;
export const quotaKey = (file: AuthFile) => `${fileName(file)}::${normalizeAuthIndex(file.auth_index ?? file.authIndex)}`;

export class QuotaRequestError extends Error {
  readonly statusCode?: number;
  constructor(message: string, statusCode?: number) {
    super(message);
    this.name = 'QuotaRequestError';
    if (typeof statusCode === 'number' && Number.isInteger(statusCode) && statusCode >= 100 && statusCode <= 599) {
      this.statusCode = statusCode;
    }
  }
}

export const readQuotaErrorStatus = (error: unknown): number | undefined => {
  if (!error || typeof error !== 'object') return undefined;
  const c = (error as { statusCode?: unknown; status_code?: unknown }).statusCode
    ?? (error as { status_code?: unknown }).status_code;
  return typeof c === 'number' && Number.isInteger(c) && c >= 100 && c <= 599 ? c : undefined;
};

const errorQuotaState = (error: unknown): QuotaState => {
  const errorStatus = readQuotaErrorStatus(error);
  return {
    status: 'error',
    rows: [],
    error: error instanceof Error ? error.message : String(error),
    ...(errorStatus !== undefined ? { errorStatus } : {}),
    failedAtMs: Date.now(),
  };
};

const ENDPOINTS: Record<QuotaProvider, string> = {
  copilot: 'https://api.github.com/copilot_internal/user',
  meta: 'https://api.meta.ai/muse-code/key',
  devin: DEVIN_QUOTA_URL,
  claude: 'https://api.anthropic.com/api/oauth/usage',
  codex: 'https://chatgpt.com/backend-api/wham/usage',
  kimi: 'https://api.kimi.com/coding/v1/usages',
  zai: 'https://api.z.ai/api/monitor/usage/quota/limit',
  xai: 'https://cli-chat-proxy.grok.com/v1/billing',
  antigravity: 'https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary',
};
const CLAUDE_PROFILE_URL = 'https://api.anthropic.com/api/oauth/profile';
const XAI_WEEKLY_URL = 'https://cli-chat-proxy.grok.com/v1/billing?format=credits';
const CODEX_RESET_CREDITS_URL = 'https://chatgpt.com/backend-api/wham/rate-limit-reset-credits';
const CODEX_RESET_CREDITS_CONSUME_URL = 'https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume';
const ANTIGRAVITY_CODE_ASSIST_URL = 'https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist';
const ANTIGRAVITY_URLS = [
  ENDPOINTS.antigravity,
  'https://daily-cloudcode-pa.sandbox.googleapis.com/v1internal:retrieveUserQuotaSummary',
  'https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary',
];

const BEARER_JSON = { Authorization: 'Bearer $TOKEN$', 'Content-Type': 'application/json' };
const HEADERS: Record<QuotaProvider, Record<string, string>> = {
  copilot: { 'User-Agent': 'copilot/1.0.114', Accept: 'application/json' },
  meta: { Accept: 'application/json', 'Content-Type': 'application/json', 'x-api-version': '1.0.0' },
  devin: DEVIN_QUOTA_HEADERS,
  claude: { ...BEARER_JSON, 'anthropic-beta': 'oauth-2025-04-20' },
  codex: { ...BEARER_JSON, 'User-Agent': 'codex-tui/0.149.1 (Mac OS 26.5.2; arm64) iTerm.app/3.6.11 (codex-tui; 0.149.1)' },
  kimi: { Authorization: 'Bearer $TOKEN$' },
  zai: { Authorization: 'Bearer $TOKEN$', Accept: 'application/json' },
  xai: {
    Authorization: 'Bearer $TOKEN$',
    'x-xai-token-auth': 'xai-grok-cli',
    'x-grok-client-version': '0.2.91',
    accept: '*/*',
    'user-agent': 'grok-pager/0.2.91 grok-shell/0.2.91 (macos; aarch64)',
  },
  antigravity: { ...BEARER_JSON, 'User-Agent': 'antigravity/hub/2.23.0 darwin/arm64' },
};

const PROVIDER_ALIASES: Record<string, QuotaProvider> = {
  'x-ai': 'xai', grok: 'xai', cognition: 'devin', anthropic: 'claude',
  'anti-gravity': 'antigravity', 'kimi-ai': 'kimi', muse: 'meta', 'github-copilot': 'copilot',
  claude: 'claude', codex: 'codex', kimi: 'kimi', xai: 'xai',
  antigravity: 'antigravity', devin: 'devin', copilot: 'copilot', meta: 'meta',
};

export const providerForFile = (file: AuthFile): QuotaProvider | null => {
  const value = readString(file, 'provider', 'type', 'account_type').toLowerCase().replace(/_/g, '-');
  if (isZaiProviderAlias(value) || (value === 'codex' && isZaiResponsesBaseUrl(readString(file, 'base_url', 'base-url', 'baseUrl')))) return 'zai';
  return PROVIDER_ALIASES[value] ?? (zaiMonitorOrigin(readString(file, 'base_url', 'base-url', 'baseUrl')) ? 'zai' : null);
};

export const quotaProviderForFile = (file: AuthFile): QuotaDisplayProvider | null => {
  const provider = providerForFile(file);
  if (provider === 'copilot' && credentialQuotaPlugin(file)) return 'plugin';
  return provider ?? (supportsPluginCredentialQuota(file) ? 'plugin' : null);
};

const parseBody = (value: unknown): unknown => {
  if (typeof value !== 'string') return value;
  try { return JSON.parse(value); } catch { return value; }
};
const numberValue = (value: unknown): number | null => {
  if (isRecord(value) && 'val' in value) return numberValue(value.val);
  if ((typeof value !== 'number' && typeof value !== 'string') || (typeof value === 'string' && !value.trim())) return null;
  const parsed = typeof value === 'number' ? value : Number(value);
  return Number.isFinite(parsed) ? parsed : null;
};
const clampPercent = (value: unknown): number | null => {
  const n = numberValue(value);
  return n === null ? null : Math.max(0, Math.min(100, n));
};
const remainingFromUsed = (value: unknown): number | null => {
  const used = clampPercent(value);
  return used === null ? null : Math.max(0, Math.min(100, 100 - used));
};
const quotaFraction = (value: unknown): number | null => {
  if (typeof value === 'string' && value.trim().endsWith('%')) {
    const parsed = Number(value.trim().slice(0, -1));
    return Number.isFinite(parsed) ? Math.max(0, Math.min(1, parsed / 100)) : null;
  }
  const n = numberValue(value);
  return n === null ? null : Math.max(0, Math.min(1, n));
};
const booleanValue = (value: unknown): boolean | null => {
  if (typeof value === 'boolean') return value;
  if (typeof value === 'number') return Number.isFinite(value) ? value !== 0 : null;
  if (typeof value === 'string') {
    const s = value.trim().toLowerCase();
    if (['true', '1', 'yes', 'y', 'on'].includes(s)) return true;
    if (['false', '0', 'no', 'n', 'off'].includes(s)) return false;
  }
  return null;
};
const isRuntimeOnly = (file: AuthFile) =>
  file.runtimeOnly === true || file.runtimeOnly === 'true' || file.runtime_only === true || file.runtime_only === 'true';

const SHORT_DT_OPTS: Intl.DateTimeFormatOptions = { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false };
const FULL_DT_OPTS: Intl.DateTimeFormatOptions = { year: 'numeric', ...SHORT_DT_OPTS };
const USD_OPTS: Intl.NumberFormatOptions = { style: 'currency', currency: 'USD' };
const TWO_DEC_OPTS: Intl.NumberFormatOptions = { maximumFractionDigits: 2 };

export const formatQuotaTimestamp = (value: string | undefined, locale: AppLocale = getCurrentLocale()): string => {
  const ms = value ? quotaResetInstant(value) : undefined;
  return ms === undefined ? '—' : formatCachedDate(locale, ms, FULL_DT_OPTS);
};

const absoluteResetLabel = (value: unknown): string | undefined => {
  const ms = quotaResetInstant(value);
  return ms === undefined ? undefined : formatCachedDate(getCurrentLocale(), ms, SHORT_DT_OPTS);
};

const relativeResetLabel = (value: unknown): string | undefined => {
  const seconds = numberValue(value);
  if (seconds === null || seconds <= 0) return undefined;
  const minutes = Math.max(1, Math.ceil(seconds / 60));
  const days = Math.floor(minutes / 1440);
  const hours = Math.floor(minutes / 60);
  if (days > 0) {
    const remH = Math.floor((minutes % 1440) / 60);
    return remH > 0 ? quotaText('quota.service.relative.daysHours', { days, hours: remH }) : quotaText('quota.service.relative.days', { days });
  }
  if (hours > 0) {
    const remM = minutes % 60;
    return remM > 0 ? quotaText('quota.service.relative.hoursMinutes', { hours, minutes: remM }) : quotaText('quota.service.relative.hours', { hours });
  }
  return quotaText('quota.service.relative.minutes', { minutes });
};

export const formatClaudeDollars = (value: number | null) =>
  value === null || !Number.isFinite(value) ? undefined : formatCachedNumber(getCurrentLocale(), value, USD_OPTS);
const formatUsdFromCents = (value: number | null) =>
  value === null ? undefined : formatCachedNumber(getCurrentLocale(), value / 100, USD_OPTS);

const FIVE_HOUR_SECONDS = 18_000;
const WEEK_SECONDS = 604_800;
const MIN_MONTH_SECONDS = 28 * 86_400;
const MAX_MONTH_SECONDS = 31 * 86_400;

const formatWindowDuration = (seconds: number | null): string => {
  if (seconds === null || seconds <= 0) return quotaText('quota.service.duration.unknown');
  if (seconds % 86_400 === 0) return quotaText('quota.service.duration.days', { count: seconds / 86_400 });
  if (seconds % 3_600 === 0) return quotaText('quota.service.duration.hours', { count: seconds / 3_600 });
  if (seconds % 60 === 0) return quotaText('quota.service.duration.minutes', { count: seconds / 60 });
  return quotaText('quota.service.duration.seconds', { count: seconds });
};

const codexResetLabel = (window: Record<string, unknown>): string | undefined =>
  absoluteResetLabel(window.reset_at ?? window.resetAt) ?? relativeResetLabel(window.reset_after_seconds ?? window.resetAfterSeconds);

const codexWindowLabel = (duration: number | null, prefix: string, kind: 'primary' | 'secondary') => {
  if (duration === FIVE_HOUR_SECONDS) return `${prefix}${quotaText('quota.service.limit.fiveHours')}`;
  if (duration === WEEK_SECONDS) return `${prefix}${quotaText('quota.service.limit.week')}`;
  if (duration !== null && duration >= MIN_MONTH_SECONDS && duration <= MAX_MONTH_SECONDS) return `${prefix}${quotaText('quota.service.limit.month')}`;
  if (duration !== null) return `${prefix}${quotaText('quota.service.limit.duration', { duration: formatWindowDuration(duration) })}`;
  return `${prefix}${quotaText(kind === 'primary' ? 'quota.service.limit.fiveHours' : 'quota.service.limit.week')}`;
};

const codexWindowRows = (value: Record<string, unknown>): QuotaRow[] => {
  const windows: Array<{ raw: unknown; kind: 'primary' | 'secondary'; prefix: string; source: Record<string, unknown> }> = [];
  const addRateLimit = (rawRateLimit: unknown, prefix: string) => {
    if (!isRecord(rawRateLimit)) return;
    const entries: typeof windows = [
      { raw: rawRateLimit.primary_window ?? rawRateLimit.primaryWindow, kind: 'primary', prefix, source: rawRateLimit },
      { raw: rawRateLimit.secondary_window ?? rawRateLimit.secondaryWindow, kind: 'secondary', prefix, source: rawRateLimit },
    ];
    const rank = ({ raw, kind }: typeof entries[number]) => {
      const d = isRecord(raw) ? numberValue(raw.limit_window_seconds ?? raw.limitWindowSeconds) : null;
      return d === FIVE_HOUR_SECONDS ? 0 : d === WEEK_SECONDS || (d !== null && d >= MIN_MONTH_SECONDS && d <= MAX_MONTH_SECONDS) ? 1 : kind === 'primary' ? 0 : 1;
    };
    windows.push(...entries.sort((a, b) => rank(a) - rank(b)));
  };
  addRateLimit(value.rate_limit ?? value.rateLimit, '');
  addRateLimit(value.code_review_rate_limit ?? value.codeReviewRateLimit, `${quotaText('quota.service.codeReview')} `);
  const additional = value.additional_rate_limits ?? value.additionalRateLimits;
  if (Array.isArray(additional)) {
    additional.forEach((item, index) => {
      if (!isRecord(item)) return;
      const name = readString(item, 'limit_name', 'limitName', 'metered_feature', 'meteredFeature')
        || quotaText('quota.service.additional', { index: index + 1 });
      addRateLimit(item.rate_limit ?? item.rateLimit, `${name} `);
    });
  }
  return windows.flatMap(({ raw, kind, prefix, source }): QuotaRow[] => {
    if (!isRecord(raw)) return [];
    const duration = numberValue(raw.limit_window_seconds ?? raw.limitWindowSeconds);
    const reached = source.limit_reached === true || source.limitReached === true || source.allowed === false;
    const resetAtMs = quotaResetFor(raw, ['reset_at', 'resetAt'], ['reset_after_seconds', 'resetAfterSeconds']);
    return [{
      label: codexWindowLabel(duration, prefix, kind),
      ...(duration && duration > 0 ? { durationSeconds: duration } : {}),
      ...(prefix ? { excludeLocalUsage: true } : {}),
      remainingPercent: remainingFromUsed(raw.used_percent ?? raw.usedPercent) ?? (reached && resetAtMs !== undefined ? 0 : null),
      reset: codexResetLabel(raw),
      resetAtMs,
    }];
  });
};

export const codexResetCreditsFor = (payload: unknown): number | undefined => {
  const value = parseBody(payload);
  if (!isRecord(value)) return undefined;
  const credits = isRecord(value.rate_limit_reset_credits) ? value.rate_limit_reset_credits
    : isRecord(value.rateLimitResetCredits) ? value.rateLimitResetCredits : null;
  const count = numberValue(credits?.available_count ?? credits?.availableCount);
  return count === null ? undefined : Math.max(0, Math.floor(count));
};

export const codexAccountCreditsFor = (payload: unknown): { balance?: string; unlimited: boolean } => {
  const value = parseBody(payload);
  if (!isRecord(value) || !isRecord(value.credits)) return { unlimited: false };
  const raw = value.credits.balance;
  const balance = typeof raw === 'number' ? String(raw) : typeof raw === 'string' && raw.trim() ? raw.trim() : undefined;
  return {
    ...(balance && /^\d+(?:\.\d+)?$/.test(balance) && Number.isFinite(Number(balance)) ? { balance } : {}),
    unlimited: value.credits.unlimited === true,
  };
};

const cmpNum = (a: number, b: number) => (a === b ? 0 : a < b ? -1 : 1);
const cmpCredits = (a: { id: string; expiresAtMs: number; grantedAtMs: number }, b: { id: string; expiresAtMs: number; grantedAtMs: number }) =>
  cmpNum(a.expiresAtMs, b.expiresAtMs) || cmpNum(a.grantedAtMs, b.grantedAtMs) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

const readCreditId = (credit: Record<string, unknown>): string => {
  for (const key of ['id', 'credit_id', 'creditId']) {
    const v = credit[key];
    if (typeof v === 'string' && v.trim()) return v.trim();
    if (typeof v === 'number' && Number.isFinite(v)) return String(v);
  }
  return '';
};

export function selectableCodexResetCredits(credits: readonly CodexResetCredit[] = [], now = Date.now()) {
  const seen = new Set<string>();
  return credits.flatMap((credit, index) => {
    const id = credit.id?.trim();
    const expiresAtMs = quotaResetInstant(credit.expiresAt);
    if (!id || !credit.expiresAt || expiresAtMs === undefined || expiresAtMs <= now) return [];
    return [{ id, index, expiresAt: credit.expiresAt, expiresAtMs, grantedAtMs: quotaResetInstant(credit.grantedAt) ?? Infinity }];
  }).sort(cmpCredits).filter(({ id }) => {
    if (seen.has(id)) return false;
    seen.add(id);
    return true;
  });
}

export const codexResetCreditDetailsFor = (payload: unknown, nowMs = Date.now()): CodexResetCreditDetails => {
  const value = parseBody(payload);
  if (!isRecord(value)) return {};
  const creditsObserved = Array.isArray(value.credits);
  const rawCredits = creditsObserved
    ? (value.credits as unknown[]).filter(isRecord).filter((c) => readString(c, 'reset_type', 'resetType') === 'codex_rate_limits' && readString(c, 'status') === 'available')
    : [];
  const availableCount = numberValue(value.available_count ?? value.availableCount);
  const applicableCount = numberValue(value.applicable_available_count ?? value.applicableAvailableCount);
  const usable = rawCredits.flatMap((credit) => {
    const rawExpiry = credit.expires_at ?? credit.expiresAt;
    const hasExpiry = rawExpiry !== undefined && rawExpiry !== null && !(typeof rawExpiry === 'string' && !rawExpiry.trim());
    const expiresAtMs = hasExpiry ? quotaResetInstant(rawExpiry) : Infinity;
    if (hasExpiry && (expiresAtMs === undefined || expiresAtMs <= nowMs)) return [];
    const expiresAt = hasExpiry ? readString(credit, 'expires_at', 'expiresAt') || undefined : undefined;
    if (hasExpiry && !expiresAt) return [];
    const grantedAt = readString(credit, 'granted_at', 'grantedAt') || undefined;
    return [{
      id: readCreditId(credit),
      ...(grantedAt ? { grantedAt } : {}),
      ...(expiresAt ? { expiresAt } : {}),
      expiresAtMs: expiresAtMs ?? Infinity,
      grantedAtMs: grantedAt ? (quotaResetInstant(grantedAt) ?? Infinity) : Infinity,
    }];
  }).sort(cmpCredits);
  const credits: CodexResetCredit[] = usable.map(({ id, grantedAt, expiresAt }) => ({
    id, ...(grantedAt ? { grantedAt } : {}), ...(expiresAt ? { expiresAt } : {}),
  }));
  const expiries = usable.map((c) => c.expiresAt).filter((e): e is string => Boolean(e));
  return {
    availableCount: availableCount === null ? usable.length || undefined : Math.max(0, Math.floor(availableCount)),
    ...(applicableCount === null ? {} : { applicableAvailableCount: Math.max(0, Math.floor(applicableCount)) }),
    earliestExpiry: expiries[0],
    expiries,
    ...(creditsObserved ? { credits, creditsObserved: true } : {}),
  };
};

const copilotQuotaRows = (quota: CopilotQuotaData): QuotaRow[] => [{
  label: quotaText('quota.service.copilot.premium'),
  excludeLocalUsage: true,
  remainingPercent: Number(quota.percentRemaining.toFixed(1)),
  ...(quota.remaining !== null && quota.entitlement !== null && quota.entitlement > 0
    ? { detail: `${quota.remaining} / ${quota.entitlement}`, preserveDetail: true } : {}),
}];

const metaQuotaRows = (quota: MetaQuotaData): QuotaRow[] => quota.windows.map((w) => ({
  label: w.id === 'weekly' ? quotaText('quota.service.weekly')
    : w.durationMinutes === undefined ? quotaText('quota.service.meta.window')
    : w.durationMinutes % 60 === 0
      ? quotaText('quota.service.meta.windowHours', { hours: w.durationMinutes / 60 })
      : quotaText('quota.service.meta.windowMinutes', { minutes: w.durationMinutes }),
  remainingPercent: w.usedPercent === null ? null : 100 - w.usedPercent,
  resetAtMs: quotaResetInstant(w.resetAt),
  ...(w.id !== 'weekly' && w.durationMinutes ? { durationSeconds: w.durationMinutes * 60 } : {}),
}));

const CLAUDE_WINDOW_KEYS = [
  ['five_hour', 'quota.service.window.fiveHour'],
  ['seven_day', 'quota.service.window.sevenDay'],
  ['seven_day_oauth_apps', 'quota.service.window.sevenDayOAuth'],
  ['seven_day_opus', 'quota.service.window.sevenDayOpus'],
  ['seven_day_sonnet', 'quota.service.window.sevenDaySonnet'],
  ['seven_day_cowork', 'quota.service.window.sevenDayCowork'],
  ['iguana_necktie', 'quota.service.window.sevenDayFable'],
] as const;

function parseClaudeRows(value: Record<string, unknown>): QuotaRow[] {
  const dollarFields = ['limit_dollars', 'used_dollars', 'remaining_dollars'];
  const dollarWindows = Object.entries(value).filter(([key, raw]) =>
    !['five_hour', 'seven_day', 'extra_usage', 'extraUsage'].includes(key) && isRecord(raw)
    && (dollarFields.some((f) => numberValue(raw[f]) !== null)
      || [...dollarFields, 'utilization', 'resets_at'].every((f) => Object.prototype.hasOwnProperty.call(raw, f))));
  const dollarKeys = new Set(dollarWindows.map(([k]) => k));
  const fableCandidates = (Array.isArray(value.limits) ? value.limits : []).filter(isRecord).filter((limit) => {
    const scope = isRecord(limit.scope) ? limit.scope : null;
    const name = readString(scope?.model, 'display_name', 'displayName').toLowerCase();
    return readString(limit, 'kind').toLowerCase() === 'weekly_scoped' && ['fable', 'fable 5'].includes(name) && numberValue(limit.percent) !== null;
  });
  const fable = fableCandidates.find((l) => l.is_active === true) ?? fableCandidates[0];
  const rows: QuotaRow[] = CLAUDE_WINDOW_KEYS.flatMap(([key, labelKey]): QuotaRow[] => {
    if (dollarKeys.has(key) || (key === 'iguana_necktie' && fable)) return [];
    const raw = value[key];
    if (!isRecord(raw) || !('utilization' in raw)) return [];
    return [{
      label: quotaText(labelKey),
      ...(key === 'seven_day_cowork' ? { excludeLocalUsage: true } : {}),
      remainingPercent: remainingFromUsed(raw.utilization),
      reset: absoluteResetLabel(raw.resets_at ?? raw.resetsAt),
      resetAtMs: quotaResetFor(raw, ['resets_at', 'resetsAt']),
    }];
  });
  if (fable) {
    rows.push({
      label: quotaText('quota.service.window.sevenDayFable'),
      remainingPercent: remainingFromUsed(fable.percent),
      reset: absoluteResetLabel(fable.resets_at ?? fable.resetsAt),
      resetAtMs: quotaResetFor(fable, ['resets_at', 'resetsAt']),
    });
  }
  for (const [key, win] of dollarWindows) {
    if (!isRecord(win)) continue;
    const limit = numberValue(win.limit_dollars);
    const used = numberValue(win.used_dollars);
    const remaining = numberValue(win.remaining_dollars);
    const utilization = numberValue(win.utilization);
    const computed = limit !== null && limit > 0
      ? remaining !== null ? (remaining / limit) * 100 : used !== null ? ((limit - used) / limit) * 100 : null
      : null;
    const details = [
      used !== null ? quotaText('quota.service.cloud.used', { value: formatClaudeDollars(used)! }) : '',
      limit !== null ? quotaText('quota.service.cloud.limit', { value: formatClaudeDollars(limit)! }) : '',
      remaining !== null ? quotaText('quota.service.cloud.remaining', { value: formatClaudeDollars(remaining)! }) : '',
    ].filter(Boolean);
    rows.push({
      label: quotaText('quota.service.cloud.label') + (key === 'iguana_necktie' ? '' : ` (${key})`),
      kind: 'cloud-credits',
      remainingPercent: clampPercent(computed) ?? (utilization !== null && utilization >= 0 && utilization <= 100 ? remainingFromUsed(utilization) : null),
      reset: absoluteResetLabel(win.resets_at ?? win.resetsAt),
      resetAtMs: quotaResetFor(win, ['resets_at', 'resetsAt']),
      detail: details.join(' · ') || undefined,
    });
  }
  const extra = isRecord(value.extra_usage) ? value.extra_usage : isRecord(value.extraUsage) ? value.extraUsage : null;
  if (extra && booleanValue(extra.is_enabled ?? extra.isEnabled) === true) {
    const monthlyLimit = numberValue(extra.monthly_limit ?? extra.monthlyLimit);
    const usedCredits = numberValue(extra.used_credits ?? extra.usedCredits);
    const computed = monthlyLimit !== null && monthlyLimit > 0 && usedCredits !== null
      ? ((monthlyLimit - usedCredits) / monthlyLimit) * 100 : null;
    const usedLabel = formatUsdFromCents(usedCredits);
    const limitLabel = formatUsdFromCents(monthlyLimit);
    rows.push({
      label: quotaText('quota.service.extraUsage'), excludeLocalUsage: true,
      remainingPercent: remainingFromUsed(extra.utilization) ?? clampPercent(computed),
      detail: usedLabel && limitLabel ? quotaText('quota.service.usedOf', { used: usedLabel, limit: limitLabel }) : undefined,
    });
  }
  return rows;
}

function parseKimiRows(value: Record<string, unknown>): QuotaRow[] {
  const items: unknown[] = Array.isArray(value.limits) ? [...value.limits] : [];
  if (isRecord(value.usage)) items.push({ ...value.usage, label: readString(value.usage, 'name', 'title') || quotaText('quota.service.weekly') });
  const rows: QuotaRow[] = items.flatMap((raw, index): QuotaRow[] => {
    if (!isRecord(raw)) return [];
    const detail = isRecord(raw.detail) ? raw.detail : raw;
    const limit = numberValue(detail.limit);
    const used = numberValue(detail.used);
    const remaining = numberValue(detail.remaining);
    const usedValue = used ?? (limit !== null && remaining !== null ? limit - remaining : null);
    if (usedValue === null && limit === null) return [];
    const win = isRecord(raw.window) ? raw.window : null;
    const duration = numberValue(win?.duration ?? raw.duration ?? detail.duration);
    const unit = (readString(win, 'timeUnit', 'time_unit') || readString(raw, 'timeUnit', 'time_unit') || readString(detail, 'timeUnit', 'time_unit'))
      .toLowerCase().replace(/^time_unit_/, '');
    const unitSeconds = unit.startsWith('week') ? 604800 : unit.startsWith('day') ? 86400
      : unit.startsWith('hour') ? 3600 : unit.startsWith('second') ? 1 : 60;
    const durText = duration !== null && duration > 0
      ? unit.startsWith('week') ? quotaText('quota.service.duration.days', { count: duration * 7 })
      : unit.startsWith('day') ? quotaText('quota.service.duration.days', { count: duration })
      : unit.startsWith('hour') ? quotaText('quota.service.duration.hours', { count: duration })
      : unit.startsWith('second') ? quotaText('quota.service.duration.seconds', { count: duration })
      : duration % 60 === 0 ? quotaText('quota.service.duration.hours', { count: duration / 60 })
      : quotaText('quota.service.duration.minutes', { count: duration }) : '';
    return [{
      ...(duration && duration > 0 ? { durationSeconds: duration * unitSeconds } : {}),
      label: readString(raw, 'label', 'name', 'title', 'scope') || readString(detail, 'name', 'title', 'scope')
        || (durText ? quotaText('quota.service.window.duration', { duration: durText }) : '')
        || quotaText('quota.service.limit.numbered', { index: index + 1 }),
      remainingPercent: clampPercent(limit !== null && limit > 0 ? (Math.max(0, limit - (usedValue ?? 0)) / limit) * 100 : (usedValue ?? 0) > 0 ? 0 : null),
      reset: absoluteResetLabel(detail.reset_at ?? detail.resetAt ?? detail.reset_time ?? detail.resetTime) ?? relativeResetLabel(detail.reset_in ?? detail.resetIn ?? detail.ttl),
      resetAtMs: quotaResetFor(detail, ['reset_at', 'resetAt', 'reset_time', 'resetTime'], ['reset_in', 'resetIn', 'ttl']),
      detail: limit === null ? undefined : `${usedValue ?? 0} / ${limit}`,
    }];
  });
  const usages = isRecord(value.usages) ? value.usages : {};
  for (const [key, labelKey] of [['limit_month_total', 'quota.service.kimi.monthlyTotal'], ['limit_month_code', 'quota.service.kimi.monthlyCode']] as const) {
    const monthly = usages[key];
    const usedRatio = isRecord(monthly) ? numberValue(monthly.used_ratio) : null;
    if (usedRatio === null || !isRecord(monthly)) continue;
    rows.push({
      label: quotaText(labelKey),
      ...(key === 'limit_month_code' ? { excludeLocalUsage: true } : {}),
      remainingPercent: remainingFromUsed(usedRatio * 100),
      reset: absoluteResetLabel(monthly.reset_time),
      resetAtMs: quotaResetFor(monthly, ['reset_time']),
    });
  }
  return rows;
}

function billingDuration(start?: string, end?: string) {
  const from = quotaResetInstant(start);
  const to = quotaResetInstant(end);
  return from && to && to > from ? { durationSeconds: (to - from) / 1000 } : {};
}

function parseXaiRows(value: Record<string, unknown>): QuotaRow[] {
  if (value.mode === 'paid-health' || value.mode === 'paid-info') {
    return [{
      label: quotaText('quota.service.xaiPaidAccount'),
      remainingPercent: null,
      detail: quotaText(value.mode === 'paid-health' ? 'quota.service.xaiPaidHealth' : 'quota.service.xaiPaidQuotaUnavailable'),
    }];
  }
  const build = (p: unknown) => isRecord(p) ? buildXaiBillingSummary((isRecord(p.config) ? p.config : p) as XaiBillingConfig) : null;
  const billing = isRecord(value.weekly) || isRecord(value.monthly) ? mergeXaiBillingSummaries(build(value.weekly), build(value.monthly)) : build(value);
  if (!billing) return [];
  const rows: QuotaRow[] = [];
  const hasWeekly = billing.periodType === 'weekly';
  if (hasWeekly) {
    rows.push({ label: quotaText('quota.service.weekly'), ...(billing.periodHours ? { durationSeconds: billing.periodHours * 3600 } : {}), remainingPercent: remainingFromUsed(billing.usagePercent), reset: absoluteResetLabel(billing.periodEnd), resetAtMs: billing.resetAtMs ?? undefined });
  }
  billing.productUsage.forEach((item) => rows.push({ label: item.product, remainingPercent: remainingFromUsed(item.usagePercent) }));
  const amount = (cap: number | null, used: number | null) => {
    const rem = cap !== null && used !== null ? Math.max(0, cap - used) : null;
    return cap === null ? formatUsdFromCents(rem) : `${formatUsdFromCents(rem)} / ${formatUsdFromCents(cap)}`;
  };
  if (billing.onDemandCapCents !== null && billing.onDemandCapCents > 0) {
    rows.push({ label: quotaText('quota.service.onDemand'), remainingPercent: remainingFromUsed(billing.onDemandUsedPercent), detail: amount(billing.onDemandCapCents, billing.onDemandUsedCents) });
  }
  if ((billing.monthlyLimitCents !== null || billing.usedCents !== null || billing.billingPeriodEnd) && !(hasWeekly && billing.monthlyLimitCents === 0 && billing.usedCents === 0)) {
    rows.push({
      label: quotaText('quota.service.monthlyIncluded'),
      ...billingDuration(billing.billingPeriodStart, billing.billingPeriodEnd),
      remainingPercent: remainingFromUsed(billing.usedPercent),
      detail: amount(billing.monthlyLimitCents, billing.includedUsedCents),
      reset: absoluteResetLabel(billing.billingPeriodEnd),
      resetAtMs: quotaResetInstant(billing.billingPeriodEnd),
    });
  }
  if (billing.prepaidBalanceCents !== null && billing.prepaidBalanceCents > 0) {
    rows.push({ label: quotaText('quota.service.prepaidBalance'), remainingPercent: null, detail: formatUsdFromCents(billing.prepaidBalanceCents) });
  }
  return rows.length ? rows : [{ label: quotaText(hasWeekly ? 'quota.service.weekly' : 'quota.service.monthlyIncluded'), remainingPercent: null }];
}

function parseAntigravityRows(value: Record<string, unknown>): QuotaRow[] {
  const nested = parseBody(value.body);
  const summary = !Array.isArray(value.groups) && isRecord(nested) ? nested : value;
  const groups = Array.isArray(summary.groups) ? summary.groups : [];
  return groups.flatMap((group): QuotaRow[] => {
    if (!isRecord(group)) return [];
    const rawGroup = readString(group, 'display_name', 'displayName');
    const groupLabel = antigravityGroupLabel(rawGroup) || quotaText('quota.service.quota');
    // Workspace plans can report access and billing terms without a per-user meter.
    const buckets = group.buckets ?? [];
    if (!Array.isArray(buckets)) return [];
    if (!buckets.length) {
      const detail = typeof group.description === 'string' ? group.description.trim() : '';
      return detail ? [{ kind: 'group-description', label: groupLabel, detail, remainingPercent: null, excludeLocalUsage: true }] : [];
    }
    const rank = (b: unknown) => {
      const w = antigravityWindow(readString(b, 'display_name', 'displayName', 'description'), readString(b, 'window'));
      return ['5h', 'five-hour', 'five_hour'].includes(w) ? 0 : ['weekly', 'week'].includes(w) ? 1 : 2;
    };
    const groupDescription = antigravityDescription(rawGroup, readString(group, 'description'));
    const weeklyExhausted = buckets.some((b) => isRecord(b)
      && antigravityWindow(readString(b, 'display_name', 'displayName', 'description'), readString(b, 'window')) === 'weekly'
      && quotaFraction(b.remaining_fraction ?? b.remainingFraction) === 0);
    return [...buckets].sort((a, b) => rank(a) - rank(b)).flatMap((bucket, index): QuotaRow[] => {
      if (!isRecord(bucket)) return [];
      const remaining = quotaFraction(bucket.remaining_fraction ?? bucket.remainingFraction);
      if (remaining === null) return [];
      const rawBucket = readString(bucket, 'display_name', 'displayName', 'description');
      const win = readString(bucket, 'window');
      const bucketLabel = antigravityBucketLabel(rawBucket, win);
      const label = bucketLabel && (buckets.length > 1 || bucketLabel !== groupLabel) ? `${groupLabel} · ${bucketLabel}` : groupLabel;
      return [{
        label: label || quotaText('quota.service.quota.numbered', { index: index + 1 }),
        groupLabel,
        groupDescription,
        windowLabel: bucketLabel,
        remainingPercent: remaining * 100,
        quotaAvailable: remaining === 1 && !(antigravityWindow(rawBucket, win) === '5h' && weeklyExhausted),
        reset: absoluteResetLabel(bucket.reset_time ?? bucket.resetTime),
        resetAtMs: quotaResetFor(bucket, ['reset_time', 'resetTime']),
        detail: [groupDescription, antigravityDescription('', readString(bucket, 'description'))].filter(Boolean).join(' · ') || undefined,
      }];
    });
  });
}

function parseCodexRows(value: Record<string, unknown>): QuotaRow[] {
  const rows = codexWindowRows(value);
  const individual = isRecord(value.spend_control) ? value.spend_control.individual_limit : undefined;
  if (isRecord(individual)) {
    const limit = numberValue(individual.limit);
    const used = numberValue(individual.used);
    const remaining = numberValue(individual.remaining);
    const locale = getCurrentLocale();
    rows.push({
      label: quotaText('quota.service.individualSpendingLimit'),
      remainingPercent: clampPercent(individual.remaining_percent)
        ?? remainingFromUsed(individual.used_percent)
        ?? (remaining !== null && limit !== null && limit > 0 ? clampPercent((remaining / limit) * 100) : null),
      reset: codexResetLabel(individual),
      resetAtMs: quotaResetFor(individual, ['reset_at'], ['reset_after_seconds']),
      detail: used !== null && limit !== null
        ? `${quotaText('quota.service.usedOf', { used: formatCachedNumber(locale, used, TWO_DEC_OPTS), limit: formatCachedNumber(locale, limit, TWO_DEC_OPTS) })} ${readString(individual, 'unit')}`.trim()
        : undefined,
    });
  }
  return rows;
}

const RECORD_ROW_PARSERS: Record<'codex' | 'claude' | 'kimi' | 'xai' | 'antigravity', (value: Record<string, unknown>) => QuotaRow[]> = {
  codex: parseCodexRows,
  claude: parseClaudeRows,
  kimi: parseKimiRows,
  xai: parseXaiRows,
  antigravity: parseAntigravityRows,
};

export const quotaRowsFor = (provider: QuotaProvider, payload: unknown, locale: AppLocale = getCurrentLocale()): QuotaRow[] => {
  if (provider === 'copilot') { const q = parseCopilotQuotaPayload(payload); return q ? copilotQuotaRows(q) : []; }
  if (provider === 'meta') { const q = parseMetaQuotaPayload(payload); return q ? metaQuotaRows(q) : []; }
  if (provider === 'zai') return zaiQuotaRows(payload, locale);
  if (provider === 'devin') return readDevinQuota(payload).windows.map((w) => ({
    label: quotaText(w.id === 'daily' ? 'quota.service.daily' : 'quota.service.weekly'),
    remainingPercent: w.remainingPercent,
    resetAtMs: w.resetAtMs,
  }));
  const value = parseBody(payload);
  return isRecord(value) ? RECORD_ROW_PARSERS[provider](value) : [];
};

const resolveProjectId = async (file: AuthFile): Promise<string> => {
  const direct = antigravityProjectFor(file);
  if (direct) return direct;
  try {
    const payload = parseBody(await managementApi.get('/credentials/download', { name: fileName(file) }));
    return isRecord(payload) ? antigravityProjectFor(payload) : '';
  } catch { return ''; }
};

const resolveXaiUserId = (file: AuthFile): string => {
  for (const source of [file, file.metadata, file.attributes].filter(isRecord)) {
    const direct = readString(source, 'sub', 'subject', 'user_id', 'userId');
    if (direct) return direct;
    for (const container of [source.oauth, source.user]) {
      const nested = isRecord(container) ? readString(container, 'sub', 'subject', 'user_id', 'userId', 'id') : '';
      if (nested) return nested;
    }
  }
  return '';
};

const requestQuotaPayload = async (
  authIndex: string,
  url: string,
  header: Record<string, string>,
  method: 'GET' | 'POST' = 'GET',
  data?: string,
  timeoutMs?: number,
  responseClock?: { serverTimeOffsetMs?: number },
) => {
  const response = await managementApi.post<Record<string, unknown>>('/requests/api-call', { authIndex, method, url, header, data }, { timeoutMs });
  const status = Number(response.status_code ?? response.statusCode ?? 0);
  if (status < 200 || status >= 300) throw new QuotaRequestError(apiCallErrorMessage(response), status);
  if (responseClock) {
    const hdr = isRecord(response.header) ? response.header : {};
    const raw = Object.entries(hdr).find(([k]) => k.toLowerCase() === 'date')?.[1];
    const serverTime = quotaResetInstant(Array.isArray(raw) ? raw[0] : raw);
    responseClock.serverTimeOffsetMs = serverTime === undefined ? undefined : serverTime - Date.now();
  }
  return parseBody(response.body ?? response.bodyText);
};

const callXaiPaidHealth = async (authIndex: string): Promise<unknown> => {
  const header = { Authorization: 'Bearer $TOKEN$', accept: 'application/json' };
  const [profile, chat] = await Promise.allSettled([
    requestQuotaPayload(authIndex, 'https://api.x.ai/v1/me', header, 'GET', undefined, 15_000),
    requestQuotaPayload(authIndex, 'https://api.x.ai/v1/chat/completions', { ...header, 'Content-Type': 'application/json' }, 'POST',
      JSON.stringify({ model: 'grok-4.5', messages: [{ role: 'user', content: 'ping' }], max_tokens: 1, stream: false }), 15_000),
  ]);
  if (chat.status === 'rejected') throw chat.reason;
  const record = profile.status === 'fulfilled' && isRecord(profile.value) ? profile.value : {};
  return { mode: 'paid-health', plan_type: 'Paid', userId: readString(record, 'user_id', 'userId') || undefined, teamId: readString(record, 'team_id', 'teamId') || undefined };
};

const callXaiQuota = async (file: AuthFile): Promise<unknown> => {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) throw new Error(quotaText('quota.service.error.missingAuthIndex'));
  if (isPaidXaiFile(file)) return callXaiPaidHealth(authIndex);
  const header = { ...HEADERS.xai };
  const userId = resolveXaiUserId(file);
  if (userId) header['x-userid'] = userId;
  const [weekly, monthly] = await Promise.allSettled([
    requestQuotaPayload(authIndex, XAI_WEEKLY_URL, header),
    requestQuotaPayload(authIndex, ENDPOINTS.xai, header),
  ]);
  const payload = { weekly: weekly.status === 'fulfilled' ? weekly.value : null, monthly: monthly.status === 'fulfilled' ? monthly.value : null };
  if (quotaRowsFor('xai', payload).length > 0) return payload;
  const billingError = weekly.status === 'rejected' && monthly.status === 'rejected' ? weekly.reason : new Error(quotaText('quota.service.error.unrecognized'));
  try { return await callXaiPaidHealth(authIndex); } catch { throw billingError; }
};

export const enrichXaiQuotaPlan = async (file: AuthFile, quota: QuotaState): Promise<QuotaState> => {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (providerForFile(file) !== 'xai' || quota.status !== 'success' || !authIndex) return quota;
  const header = { ...HEADERS.xai };
  const userId = resolveXaiUserId(file);
  if (userId) header['x-userid'] = userId;
  const [user, settings] = await Promise.allSettled([
    requestQuotaPayload(authIndex, 'https://cli-chat-proxy.grok.com/v1/user?include=subscription', header, 'GET', undefined, 8_000),
    requestQuotaPayload(authIndex, 'https://cli-chat-proxy.grok.com/v1/settings', header, 'GET', undefined, 8_000),
  ]);
  const readPlan = (res: PromiseSettledResult<unknown>, keys: string[]) => {
    if (res.status !== 'fulfilled' || !isRecord(res.value)) return '';
    for (const k of keys) {
      const v = res.value[k];
      if (typeof v === 'string' && v.trim()) return v.trim();
    }
    return '';
  };
  const plan = readPlan(settings, ['subscription_tier_display', 'subscriptionTierDisplay'])
    || readPlan(user, ['subscriptionTier', 'subscription_tier']);
  return plan ? { ...quota, plan } : quota;
};

const xaiBillingPlan = (payload: unknown): string | undefined => {
  if (!isRecord(payload)) return undefined;
  for (const cfg of [payload.monthly, payload.weekly, payload].filter(isRecord).map((r) => (isRecord(r.config) ? r.config : r))) {
    const limit = buildXaiBillingSummary(cfg as XaiBillingConfig)?.monthlyLimitCents;
    if (limit === 150_000) return 'SuperGrok Heavy';
    if (limit === 15_000) return 'SuperGrok';
  }
  return undefined;
};

const loadClaudePlan = async (file: AuthFile): Promise<string | undefined> => {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) return undefined;
  try {
    const payload = await requestQuotaPayload(authIndex, CLAUDE_PROFILE_URL, HEADERS.claude);
    if (!isRecord(payload)) return undefined;
    const acc = isRecord(payload.account) ? payload.account : null;
    const org = isRecord(payload.organization) ? payload.organization : null;
    if (booleanValue(acc?.has_claude_max) === true) return 'Max';
    if (booleanValue(acc?.has_claude_pro) === true) return 'Pro';
    if (readString(org, 'organization_type').toLowerCase() === 'claude_team' && readString(org, 'subscription_status').toLowerCase() === 'active') return 'Team';
    if (booleanValue(acc?.has_claude_max) === false && booleanValue(acc?.has_claude_pro) === false) return 'Free';
  } catch {}
  return undefined;
};

const ANTIGRAVITY_PLANS: Record<string, string> = {
  'free-tier': 'Free', 'g1-pro-tier': 'Pro', 'g1-ultra-tier': 'Ultra', 'g1-ultra-lite-tier': 'Ultra Lite',
};

const loadAntigravityPlan = async (file: AuthFile): Promise<string | undefined> => {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) return undefined;
  try {
    const payload = await requestQuotaPayload(authIndex, ANTIGRAVITY_CODE_ASSIST_URL, HEADERS.antigravity, 'POST', JSON.stringify({ metadata: { ideType: 'ANTIGRAVITY' } }));
    if (!isRecord(payload)) return undefined;
    const currentTier = isRecord(payload.currentTier) ? payload.currentTier : isRecord(payload.current_tier) ? payload.current_tier : null;
    const paidTier = isRecord(payload.paidTier) ? payload.paidTier : isRecord(payload.paid_tier) ? payload.paid_tier : null;
    const tier = readString(paidTier, 'id') ? paidTier : currentTier;
    const tierId = readString(tier, 'id').toLowerCase();
    return ANTIGRAVITY_PLANS[tierId] || readString(tier, 'name') || tierId || undefined;
  } catch { return undefined; }
};

async function callUpstreamQuota(file: AuthFile, provider: QuotaProvider, resolvedCodexAccountId?: string, responseClock?: { serverTimeOffsetMs?: number }): Promise<unknown> {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) throw new Error(quotaText('quota.service.error.missingAuthIndex'));
  if (provider === 'devin') {
    if (!readString(file, 'name')) throw new Error(quotaText('quota.service.error.missingAuthIndex'));
    return requestQuotaPayload(authIndex, DEVIN_QUOTA_URL, DEVIN_QUOTA_HEADERS, 'POST', DEVIN_QUOTA_DATA, undefined, responseClock);
  }
  const header = { ...HEADERS[provider] };
  if (provider === 'codex') {
    const accountId = resolvedCodexAccountId ?? resolveCodexMetadata(file).accountId;
    if (accountId) header['Chatgpt-Account-Id'] = accountId;
  }
  const project = provider === 'antigravity' ? await resolveProjectId(file) : '';
  if (provider === 'antigravity' && !project) throw new Error(quotaText('quota.service.error.missingProject'));
  const urls = provider === 'antigravity' ? ANTIGRAVITY_URLS : [ENDPOINTS[provider]];
  let lastError = '';
  let lastStatus: number | undefined;
  let hadSuccess = false;
  for (const url of urls) {
    try {
      const payload = await requestQuotaPayload(
        authIndex, url, header, provider === 'antigravity' ? 'POST' : 'GET',
        project ? JSON.stringify({ project }) : undefined, undefined, provider === 'antigravity' ? responseClock : undefined,
      );
      if (provider === 'antigravity') {
        hadSuccess = true;
        if (!quotaRowsFor('antigravity', payload).length) { lastError = quotaText('quota.service.error.antigravityEmpty'); lastStatus = undefined; continue; }
      }
      return payload;
    } catch (error) {
      lastError = error instanceof Error ? error.message : String(error);
      lastStatus = readQuotaErrorStatus(error);
    }
  }
  const msg = lastError || quotaText(hadSuccess ? 'quota.service.error.upstreamEmpty' : 'quota.service.error.noResponse');
  throw lastStatus !== undefined ? new QuotaRequestError(msg, lastStatus) : new Error(msg);
}

const callCodexResetCredits = async (file: AuthFile, accountId: string): Promise<CodexResetCreditDetails> => {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) throw new Error(quotaText('quota.service.error.missingResetAuthIndex'));
  const header: Record<string, string> = { ...HEADERS.codex, Accept: 'application/json', 'OpenAI-Beta': 'codex-1', Originator: 'Codex Desktop', ...(accountId ? { 'Chatgpt-Account-Id': accountId } : {}) };
  const payload = await requestQuotaPayload(authIndex, CODEX_RESET_CREDITS_URL, header, 'GET', undefined, 8_000);
  if (!isRecord(payload) || !['credits', 'available_count', 'availableCount', 'applicable_available_count', 'applicableAvailableCount'].some((k) => k in payload)) {
    throw new Error(quotaText('quota.service.error.resetCreditsInvalid'));
  }
  return codexResetCreditDetailsFor(payload);
};

const callCodexSubscriptions = (authIndex: string, accountId: string) =>
  requestQuotaPayload(authIndex, codexSubscriptionsUrl(accountId), codexSubscriptionHeaders(CODEX_SUBSCRIPTION_PATH), 'GET', undefined, 8_000);

const loadCodexSubscription = (authIndex: string, accountId: string, organizationId: string): Promise<CodexSubscriptionSnapshot | undefined> =>
  authIndex ? resolveCodexSubscriptionStatus(
    { accountId, organizationId },
    () => requestQuotaPayload(authIndex, codexAccountsCheckUrl(), codexSubscriptionHeaders(CODEX_ACCOUNTS_CHECK_PATH), 'GET', undefined, 8_000),
    (id) => callCodexSubscriptions(authIndex, id),
  ) : Promise.resolve(undefined);

async function callKimiQuota(file: AuthFile): Promise<{ payload: unknown; plan?: string }> {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) throw new Error(quotaText('quota.service.error.missingAuthIndex'));
  const gen = captureQuotaCacheGeneration();
  const assertCurrent = () => { if (captureQuotaCacheGeneration() !== gen) throw new Error(quotaText('quota.service.kimi.staleRequest')); };
  let url: string;
  try {
    if (!readString(file, 'name') || isRuntimeOnly(file)) throw new Error();
    url = parseKimiQuotaUrl(await managementApi.get('/credentials/download', { name: file.name as string }), file);
  } catch { throw new Error(quotaText('quota.service.kimi.domainUnavailable')); }
  assertCurrent();
  const payload = await requestQuotaPayload(authIndex, url, HEADERS.kimi);
  assertCurrent();
  let plan: string | undefined;
  try {
    plan = parseKimiPlanName(await requestQuotaPayload(authIndex, url.replace(/\/usages$/, '/me'), { ...HEADERS.kimi, Accept: 'application/json' }, 'GET', undefined, 8_000));
  } catch {}
  assertCurrent();
  return { payload, plan };
}

async function callCopilotQuota(file: AuthFile): Promise<QuotaState> {
  const unavailable = () => new Error(quotaText('quota.service.copilot.unavailable'));
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  const name = readString(file, 'name').trim();
  if (credentialQuotaPlugin(file) || !authIndex || !name || booleanValue(file.disabled) === true || isRuntimeOnly(file)) throw unavailable();
  const gen = captureQuotaCacheGeneration();
  try {
    const cred = parseBody(await managementApi.get('/credentials/download', { name }));
    if (captureQuotaCacheGeneration() !== gen || !isRecord(cred) || cred.type !== 'copilot') throw unavailable();
    const token = cred.refresh_token;
    if (typeof token !== 'string' || !/^[A-Za-z0-9._~-]+$/.test(token)) throw unavailable();
    const res = await managementApi.post<Record<string, unknown>>('/requests/api-call', {
      authIndex, method: 'GET', url: ENDPOINTS.copilot, header: { Authorization: `Bearer ${token}`, ...HEADERS.copilot },
    });
    if (captureQuotaCacheGeneration() !== gen) throw unavailable();
    const status = Number(res.status_code ?? res.statusCode ?? 0);
    if (!(status >= 200 && status < 300)) throw new QuotaRequestError(quotaText('quota.service.copilot.unavailable'), Number.isFinite(status) ? status : undefined);
    const quota = parseCopilotQuotaPayload(res.body ?? res.bodyText);
    if (!quota) throw unavailable();
    return { status: 'success', rows: copilotQuotaRows(quota), fetchedAt: Date.now() };
  } catch (error) {
    if (error instanceof QuotaRequestError) throw error;
    throw unavailable();
  }
}

async function callMetaQuota(file: AuthFile): Promise<QuotaState> {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) throw new Error(quotaText('quota.service.error.missingAuthIndex'));
  const gen = captureQuotaCacheGeneration();
  const assertCurrent = () => { if (captureQuotaCacheGeneration() !== gen) throw new Error(quotaText('quota.service.meta.staleRequest')); };
  let cred: unknown;
  try {
    if (!readString(file, 'name') || isRuntimeOnly(file)) throw new Error();
    cred = parseBody(await managementApi.get('/credentials/download', { name: file.name as string }));
  } catch { assertCurrent(); throw new Error(quotaText('quota.service.meta.credentialUnavailable')); }
  assertCurrent();
  if (!isRecord(cred)) throw new Error(quotaText('quota.service.meta.credentialUnavailable'));
  const dcaToken = typeof cred.dca_token === 'string' ? cred.dca_token.trim() : '';
  if (!/^dca:[^\s]+$/.test(dcaToken)) throw new Error(quotaText('quota.service.meta.missingDcaToken'));
  let res: Record<string, unknown>;
  try {
    res = await managementApi.post<Record<string, unknown>>('/requests/api-call', {
      authIndex, method: 'POST', url: ENDPOINTS.meta, header: { ...HEADERS.meta, Authorization: `Bearer ${dcaToken}` }, data: '{}',
    });
  } catch { assertCurrent(); throw new Error(quotaText('quota.service.meta.requestFailed')); }
  assertCurrent();
  const status = Number(res.status_code ?? res.statusCode ?? 0);
  if (!(status >= 200 && status < 300)) {
    throw new QuotaRequestError(`${quotaText('quota.service.meta.requestFailed')} (${Number.isFinite(status) ? status : 0})`, Number.isFinite(status) ? status : undefined);
  }
  const quota = parseMetaQuotaPayload(res.body ?? res.bodyText);
  if (!quota) throw new Error(quotaText('quota.service.meta.invalidResponse'));
  return { status: 'success', rows: metaQuotaRows(quota), plan: quota.plan, fetchedAt: Date.now() };
}

async function loadQuotaSnapshot(file: AuthFile, locale: AppLocale = getCurrentLocale()): Promise<QuotaState> {
  if (quotaProviderForFile(file) === 'plugin') return loadPluginCredentialQuota(file);
  const provider = providerForFile(file);
  if (!provider) return { status: 'error', rows: [], error: quotaText('quota.service.error.unsupportedProvider') };
  try {
    if (booleanValue(file.disabled) === true) throw new Error(quotaText('quota.fileDisabled'));
    if (provider === 'copilot') return await callCopilotQuota(file);
    if (provider === 'meta') return await callMetaQuota(file);
    const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
    const codexMeta = provider === 'codex' ? resolveCodexMetadata(file) : undefined;
    const codexAccountId = codexMeta?.accountId || '';
    const responseClock: { serverTimeOffsetMs?: number } = {};
    const kimi = provider === 'kimi' ? await callKimiQuota(file) : undefined;
    const zai = provider === 'zai' ? await callZaiQuota(file, locale) : undefined;
    let resetCreditsError: string | undefined;
    const [payload, detectedPlan, resetCreditDetails, claudeResetGrants, initialSub] = await Promise.all([
      zai ? Promise.resolve(zai.payload) : kimi ? Promise.resolve(kimi.payload) : provider === 'xai' ? callXaiQuota(file) : callUpstreamQuota(file, provider, codexAccountId, responseClock),
      provider === 'claude' ? loadClaudePlan(file) : provider === 'antigravity' ? loadAntigravityPlan(file) : Promise.resolve(zai?.plan ?? kimi?.plan),
      provider === 'codex' ? callCodexResetCredits(file, codexAccountId).catch((e) => { resetCreditsError = e instanceof Error ? e.message : String(e); return null; }) : Promise.resolve(null),
      provider === 'claude' ? readClaudeResetGrants(authIndex).catch(() => { resetCreditsError = quotaText('quota.claude.readError'); return undefined; }) : Promise.resolve(undefined),
      provider === 'codex' ? loadCodexSubscription(authIndex, codexAccountId, codexOrganizationIdFor(file)).catch(() => undefined) : Promise.resolve(undefined),
    ]);
    let liveSub = initialSub;
    if (provider === 'codex' && !liveSub && !codexAccountId && authIndex && isRecord(payload)) {
      const usageAccId = readString(payload, 'account_id', 'accountId');
      if (usageAccId) {
        try {
          const parsed = parseCodexSubscriptionSnapshot(await callCodexSubscriptions(authIndex, usageAccId), usageAccId);
          if (isFreeWithoutActiveSubscription(parsed)) liveSub = { accountId: usageAccId, plan: 'free', confirmedFree: true };
          else if (parsed.subscriptionActiveUntil || parsed.plan) liveSub = { ...parsed, confirmedFree: false };
        } catch {}
      }
    }
    const rows = quotaRowsFor(provider, payload, locale);
    if (!rows.length) return { status: 'error', rows: [], error: quotaText('quota.service.error.unrecognized') };
    const resetCredits = provider === 'codex'
      ? resetCreditDetails?.availableCount ?? codexResetCreditsFor(payload)
      : claudeResetGrants?.grants.reduce((sum, g) => sum + g.resetsLeft, 0);
    const usageCreditDetails = provider === 'codex' && isRecord(payload)
      ? codexResetCreditDetailsFor(payload.rate_limit_reset_credits ?? payload.rateLimitResetCredits) : {};
    const accountCredits = provider === 'codex' ? codexAccountCreditsFor(payload) : { unlimited: false };
    const devin = provider === 'devin' ? readDevinQuota(payload) : undefined;
    const resolvedCodexAccountId = liveSub?.accountId || codexAccountId;
    const fetchedAt = Date.now();
    return {
      status: 'success',
      rows,
      plan: (devin ? devin.plan : detectedPlan) ?? (provider === 'xai' ? xaiBillingPlan(payload) : undefined)
        ?? (readString(isRecord(payload) ? payload : {}, 'plan_type', 'planType') || liveSub?.plan || codexMeta?.plan),
      creditBalance: accountCredits.balance,
      creditsUnlimited: accountCredits.unlimited,
      subscriptionActiveUntil: devin ? devin.subscriptionActiveUntil : liveSub?.confirmedFree ? undefined : liveSub?.subscriptionActiveUntil ?? codexMeta?.subscriptionActiveUntil,
      ...(provider === 'codex' && liveSub && (liveSub.confirmedFree || liveSub.subscriptionActiveUntil) ? { subscriptionSyncedAt: fetchedAt } : {}),
      ...(liveSub?.confirmedFree ? { subscriptionConfirmedFree: true } : {}),
      ...(provider === 'codex' && resolvedCodexAccountId ? { codexAccountId: resolvedCodexAccountId } : {}),
      claudeResetGrants,
      resetCreditsError,
      resetCreditsApplicable: provider === 'claude' ? undefined : usageCreditDetails.applicableAvailableCount ?? resetCreditDetails?.applicableAvailableCount ?? resetCredits,
      resetCredits,
      resetCreditItems: resetCreditDetails?.creditsObserved ? resetCreditDetails.credits : usageCreditDetails.credits,
      resetCreditExpiries: resetCreditDetails?.creditsObserved ? resetCreditDetails.expiries : usageCreditDetails.expiries,
      resetCreditsEarliestExpiry: resetCreditDetails?.earliestExpiry ?? usageCreditDetails.earliestExpiry
        ?? claudeResetGrants?.grants.filter((g) => g.resetsLeft > 0 && g.endsAt).map((g) => g.endsAt!).sort((a, b) => Date.parse(a) - Date.parse(b))[0],
      serverTimeOffsetMs: responseClock.serverTimeOffsetMs,
      fetchedAt,
    };
  } catch (error) {
    return errorQuotaState(error);
  }
}

const createRedeemRequestId = () =>
  typeof globalThis.crypto?.randomUUID === 'function'
    ? globalThis.crypto.randomUUID()
    : 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (c) => {
      const r = Math.floor(Math.random() * 16);
      return (c === 'x' ? r : (r & 0x3) | 0x8).toString(16);
    });

async function consumeCodexResetCreditSnapshot(file: AuthFile, selectedId: string, isCurrent: () => boolean): Promise<QuotaState> {
  if (providerForFile(file) !== 'codex') throw new Error(quotaText('quota.service.error.codexResetOnly'));
  if (booleanValue(file.disabled) === true) throw new Error(quotaText('quota.fileDisabled'));
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) throw new Error(quotaText('quota.service.error.missingConsumeAuthIndex'));
  const cachedQuota = getQuotaCacheSnapshot()[quotaKey(file)];
  const accountId = resolveCodexMetadata(file).accountId || cachedQuota?.codexAccountId || '';
  const header = { ...HEADERS.codex, ...(accountId ? { 'Chatgpt-Account-Id': accountId } : {}) };
  const creditId = selectedId?.trim();
  const unavailable = () => new Error(quotaText('quota.resetCard.unavailable'));
  if (!creditId || !isCurrent()) throw unavailable();
  const latest = await callCodexResetCredits(file, accountId);
  if (!isCurrent() || latest.availableCount === 0
    || !selectableCodexResetCredits(latest.credits).some(card => card.id === creditId)) throw unavailable();

  const result = await requestQuotaPayload(authIndex, CODEX_RESET_CREDITS_CONSUME_URL, header, 'POST', JSON.stringify({
    redeem_request_id: createRedeemRequestId(), credit_id: creditId,
  }));
  if (!isRecord(result) || (result.code !== 'reset' && result.code !== 'already_redeemed')) {
    throw new Error(quotaText('quota.resetCard.unconfirmed'));
  }

  // Redemption has completed. A follow-up failure must never trigger another redemption.
  if (!isCurrent()) throw unavailable();
  try {
    await resetAuthFileCooldown(authIndex);
  } catch {
    return { status: 'error', rows: [], actionResult: { action: 'reset', status: 'cooldown-error' },
      error: quotaText('quota.resetCard.cooldownFailed') };
  }
  if (!isCurrent()) throw unavailable();
  const refreshed = await loadQuotaSnapshot(file);
  if (refreshed.resetCreditsError) {
    return { status: 'error', rows: [], error: refreshed.resetCreditsError };
  }
  return refreshed;
}

const quotaRequests = new Map<string, Promise<QuotaState>>();
const quotaMutationRequests = new Map<string, Promise<QuotaState>>();

export function loadQuota(file: AuthFile, locale: AppLocale = getCurrentLocale()): Promise<QuotaState> {
  const key = quotaKey(file);
  const reset = quotaMutationRequests.get(key);
  if (reset) return reset.catch(errorQuotaState);
  const existing = quotaRequests.get(key);
  if (existing) return existing;
  const req = loadQuotaSnapshot(file, locale).finally(() => { if (quotaRequests.get(key) === req) quotaRequests.delete(key); });
  quotaRequests.set(key, req);
  return req;
}

function runQuotaMutation(file: AuthFile, mutate: () => Promise<QuotaState>): Promise<QuotaState> {
  const key = quotaKey(file);
  const existing = quotaMutationRequests.get(key);
  if (existing) return existing;
  const req = (async () => { await quotaRequests.get(key); return mutate(); })()
    .finally(() => { if (quotaMutationRequests.get(key) === req) quotaMutationRequests.delete(key); });
  quotaMutationRequests.set(key, req);
  return req;
}

export function consumeCodexResetCredit(file: AuthFile, selectedId: string): Promise<QuotaState> {
  const generation = captureQuotaCacheGeneration();
  const revision = selectedTargetRevision();
  const isCurrent = () => generation === captureQuotaCacheGeneration() && revision === selectedTargetRevision();
  return runQuotaMutation(file, () => consumeCodexResetCreditSnapshot(file, selectedId, isCurrent));
}

export function consumeClaudeResetCredit(file: AuthFile): Promise<QuotaState> {
  const gen = captureQuotaCacheGeneration();
  return runQuotaMutation(file, async () => {
    const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
    if (captureQuotaCacheGeneration() !== gen || providerForFile(file) !== 'claude' || booleanValue(file.disabled) === true || !authIndex) {
      throw new Error(quotaText('quota.claude.blocked'));
    }
    const key = quotaKey(file);
    const pending = resetGrantOperations.inspect(key);
    const grantId = pending && !pending.code ? pending.grantId : selectResetGrant(await readClaudeResetGrants(authIndex), Date.now())?.id;
    if (!grantId || captureQuotaCacheGeneration() !== gen) throw new Error(quotaText('quota.claude.blocked'));
    try {
      const answer = await resetGrantOperations.run(key, authIndex, grantId);
      if (answer.unresolved) throw new Error(quotaText('quota.claude.unknown'));
      if (answer.code !== 'reset' && answer.code !== 'already_used') throw new Error(quotaText(`quota.claude.${answer.code}`));
    } catch (error) {
      const op = resetGrantOperations.inspect(key);
      if (op && !op.code) throw new Error(quotaText(Date.now() - op.createdAt >= RETRY_WINDOW_MS ? 'quota.claude.expired' : 'quota.claude.unknown'));
      throw error;
    }
    return loadQuotaSnapshot(file);
  });
}

export const quotaResetExpiries = (quota: QuotaState): string[] =>
  (quota.resetCreditExpiries ?? (quota.resetCreditsEarliestExpiry ? [quota.resetCreditsEarliestExpiry] : []))
    .slice().sort((a, b) => (quotaResetInstant(a) ?? Infinity) - (quotaResetInstant(b) ?? Infinity));
