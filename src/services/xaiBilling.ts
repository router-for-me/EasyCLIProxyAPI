import { isRecord, readString } from './managementApi';
import { quotaResetInstant } from './quotaTime';

export interface XaiBillingCent { val?: number | string; }
export interface XaiBillingPeriod { type?: string; start?: string; end?: string; }
export interface XaiBillingProductUsage {
  product?: string;
  usagePercent?: number | string | null;
  usage_percent?: number | string | null;
}
export interface XaiBillingConfig {
  currentPeriod?: XaiBillingPeriod | null;
  current_period?: XaiBillingPeriod | null;
  creditUsagePercent?: number | string | null;
  credit_usage_percent?: number | string | null;
  productUsage?: XaiBillingProductUsage[] | null;
  product_usage?: XaiBillingProductUsage[] | null;
  monthlyLimit?: XaiBillingCent | number | string | null;
  monthly_limit?: XaiBillingCent | number | string | null;
  used?: XaiBillingCent | number | string | null;
  prepaidBalance?: XaiBillingCent | number | string | null;
  prepaid_balance?: XaiBillingCent | number | string | null;
  onDemandCap?: XaiBillingCent | number | string | null;
  on_demand_cap?: XaiBillingCent | number | string | null;
  onDemandUsed?: XaiBillingCent | number | string | null;
  on_demand_used?: XaiBillingCent | number | string | null;
  billingPeriodStart?: string;
  billing_period_start?: string;
  billingPeriodEnd?: string;
  billing_period_end?: string;
}
export interface XaiBillingPayload { config?: XaiBillingConfig | null; }
export type XaiBillingPeriodType = 'weekly' | 'monthly' | 'unknown';
export interface XaiProductUsageSummary { product: string; usagePercent: number | null; }
export interface XaiBillingSummary {
  mode: 'billing' | 'paid-health';
  source?: 'cli-chat-proxy' | 'api.x.ai-fallback';
  planType?: 'paid';
  healthStatus?: 'chat-ok';
  userId?: string;
  teamId?: string;
  periodType: XaiBillingPeriodType;
  usagePercent: number | null;
  periodStart?: string;
  periodEnd?: string;
  productUsage: XaiProductUsageSummary[];
  monthlyLimitCents: number | null;
  usedCents: number | null;
  prepaidBalanceCents: number | null;
  includedUsedCents: number | null;
  onDemandCapCents: number | null;
  onDemandUsedCents: number | null;
  onDemandUsedPercent: number | null;
  billingPeriodStart?: string;
  billingPeriodEnd?: string;
  usedPercent: number | null;
  resetAtMs?: number | null;
  periodHours?: number | null;
}

const num = (value: unknown): number | null => {
  if (typeof value === 'number') return Number.isFinite(value) ? value : null;
  if (typeof value === 'string' && value.trim()) {
    const parsed = Number(value.trim());
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
};
const str = (value: unknown): string | undefined => {
  if (typeof value === 'string') return value.trim() || undefined;
  return typeof value === 'number' && Number.isFinite(value) ? String(value) : undefined;
};
const cent = (value: XaiBillingConfig['monthlyLimit']): number | null =>
  isRecord(value) ? num(value.val) : num(value);

const resetMs = (value: unknown): number | null => {
  if (typeof value === 'string' && value.trim()) {
    const ms = new Date(value.trim().replace(/(\.\d{6})\d+/, '$1')).getTime();
    if (Number.isFinite(ms)) return ms;
  }
  const ms = quotaResetInstant(value);
  return ms ?? null;
};

const periodInstants = (start?: string, end?: string) => {
  const resetAtMs = resetMs(end);
  const startMs = resetMs(start);
  return {
    resetAtMs,
    periodHours: resetAtMs !== null && startMs !== null && resetAtMs > startMs ? (resetAtMs - startMs) / 3_600_000 : null,
  };
};

export function buildXaiBillingSummary(config: XaiBillingConfig | null | undefined): XaiBillingSummary | null {
  if (!config || typeof config !== 'object') return null;
  const currentPeriod = config.currentPeriod ?? config.current_period ?? null;
  const rawType = str(currentPeriod?.type)?.toLowerCase() ?? '';
  const periodType: XaiBillingPeriodType = rawType.includes('weekly') ? 'weekly' : rawType.includes('monthly') ? 'monthly' : 'unknown';
  const creditUsagePercent = num(config.creditUsagePercent ?? config.credit_usage_percent);
  const billingPeriodStart = str(config.billingPeriodStart ?? config.billing_period_start);
  const billingPeriodEnd = str(config.billingPeriodEnd ?? config.billing_period_end);
  const periodStart = str(currentPeriod?.start) ?? billingPeriodStart;
  const periodEnd = str(currentPeriod?.end) ?? billingPeriodEnd;
  const rawProducts = config.productUsage ?? config.product_usage;
  const productUsage: XaiProductUsageSummary[] = Array.isArray(rawProducts)
    ? rawProducts.flatMap((item, index) => item && typeof item === 'object'
      ? [{ product: readString(item, 'product') || `Product ${index + 1}`, usagePercent: num(item.usagePercent ?? item.usage_percent) }]
      : [])
    : [];

  const monthlyLimitCents = cent(config.monthlyLimit ?? config.monthly_limit);
  const usedCents = cent(config.used);
  const prepaidBalanceCents = cent(config.prepaidBalance ?? config.prepaid_balance);
  const onDemandCapCents = cent(config.onDemandCap ?? config.on_demand_cap);
  const includedUsedCents = usedCents === null ? null
    : monthlyLimitCents !== null && monthlyLimitCents > 0 ? Math.min(usedCents, monthlyLimitCents) : usedCents;
  const onDemandUsedCents = cent(config.onDemandUsed ?? config.on_demand_used)
    ?? (usedCents !== null && monthlyLimitCents !== null ? Math.max(0, usedCents - monthlyLimitCents) : null);
  const usedPercent = monthlyLimitCents !== null && monthlyLimitCents > 0 && includedUsedCents !== null
    ? (includedUsedCents / monthlyLimitCents) * 100 : null;
  const onDemandUsedPercent = onDemandCapCents !== null && onDemandCapCents > 0 && onDemandUsedCents !== null
    ? (onDemandUsedCents / onDemandCapCents) * 100 : null;

  const hasWeekly = creditUsagePercent !== null || periodType === 'weekly' || productUsage.length > 0;
  const hasMonthly = monthlyLimitCents !== null || usedCents !== null || (!hasWeekly && (onDemandCapCents !== null || Boolean(billingPeriodEnd)));
  if (!hasWeekly && !hasMonthly && prepaidBalanceCents === null) return null;

  const resolvedStart = hasWeekly ? periodStart : billingPeriodStart;
  const resolvedEnd = hasWeekly ? periodEnd : billingPeriodEnd;
  return {
    mode: 'billing',
    source: 'cli-chat-proxy',
    periodType: hasWeekly ? (periodType === 'unknown' ? 'weekly' : periodType) : 'monthly',
    usagePercent: hasWeekly ? creditUsagePercent : usedPercent,
    periodStart: resolvedStart,
    periodEnd: resolvedEnd,
    productUsage,
    monthlyLimitCents,
    usedCents,
    prepaidBalanceCents,
    includedUsedCents,
    onDemandCapCents,
    onDemandUsedCents,
    onDemandUsedPercent,
    billingPeriodStart: hasMonthly ? billingPeriodStart : undefined,
    billingPeriodEnd: hasMonthly ? billingPeriodEnd : undefined,
    usedPercent,
    ...periodInstants(resolvedStart, resolvedEnd),
  };
}

export function mergeXaiBillingSummaries(primary: XaiBillingSummary | null, fallback: XaiBillingSummary | null): XaiBillingSummary | null {
  if (!primary) return fallback;
  if (!fallback) return primary;
  const period = primary.periodType !== 'unknown' ? primary : fallback.periodType !== 'unknown' ? fallback : primary;
  return {
    mode: 'billing',
    source: 'cli-chat-proxy',
    periodType: period.periodType,
    usagePercent: period.usagePercent,
    periodStart: period.periodStart,
    periodEnd: period.periodEnd,
    ...periodInstants(period.periodStart, period.periodEnd),
    productUsage: primary.productUsage.length > 0 ? primary.productUsage : fallback.productUsage,
    monthlyLimitCents: primary.monthlyLimitCents ?? fallback.monthlyLimitCents,
    usedCents: primary.usedCents ?? fallback.usedCents,
    prepaidBalanceCents: primary.prepaidBalanceCents ?? fallback.prepaidBalanceCents,
    includedUsedCents: primary.includedUsedCents ?? fallback.includedUsedCents,
    onDemandCapCents: primary.onDemandCapCents ?? fallback.onDemandCapCents,
    onDemandUsedCents: primary.onDemandUsedCents ?? fallback.onDemandUsedCents,
    onDemandUsedPercent: primary.onDemandUsedPercent ?? fallback.onDemandUsedPercent,
    billingPeriodStart: primary.billingPeriodStart ?? fallback.billingPeriodStart,
    billingPeriodEnd: primary.billingPeriodEnd ?? fallback.billingPeriodEnd,
    usedPercent: primary.usedPercent ?? fallback.usedPercent,
  };
}
