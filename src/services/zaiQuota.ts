import { isZaiResponsesBaseUrl } from './zaiCodingPlan';
import { captureQuotaCacheGeneration } from './quotaCache';
import { apiCallErrorMessage, isRecord, managementApi, normalizeAuthIndex, readString } from './managementApi';
import { providerKeyIsDisabled } from './providerGroups';
import { getCurrentLocale, translate, type AppLocale } from '../i18n';

type AuthFile = Record<string, unknown>;
type QuotaRow = { durationSeconds?: number; label: string; remainingPercent: number | null; resetAtMs?: number; detail?: string };

const ZAI_HOSTS = new Set(['api.z.ai', 'open.bigmodel.cn', 'dev.bigmodel.cn']);
export const ZAI_CODING_PLAN_BASE_URL = 'https://api.z.ai/api/coding/paas/v4';
export const ZAI_CODING_PLAN_BASE_URL_CN = 'https://open.bigmodel.cn/api/coding/paas/v4';
const ZAI_DEFAULT_ORIGIN = 'https://api.z.ai';
const ZAI_QUOTA_PATH = '/api/monitor/usage/quota/limit';
const ZAI_SUBSCRIPTION_PATH = '/api/biz/subscription/list';
const CONFIG_FAMILIES = ['openai-compatibility', 'claude', 'codex'] as const;

const zaiText = (key: Parameters<typeof translate>[1], variables?: Parameters<typeof translate>[2], locale: AppLocale = getCurrentLocale()) =>
  translate(locale, key, variables);

const ZAI_BASE_ALIASES = ['zai', 'z-ai', 'z.ai', 'zhipu', 'zhipuai', 'glm', 'bigmodel', 'glm-cn'];
const ZAI_ALIASES = new Set([...ZAI_BASE_ALIASES, ...ZAI_BASE_ALIASES.filter((a) => a !== 'z-ai').map((a) => `openai-compatible-${a}`)]);
export const isZaiProviderAlias = (value: string): boolean => ZAI_ALIASES.has(value);

export function zaiMonitorOrigin(value: unknown): string | null {
  if (typeof value !== 'string' || !value.trim()) return null;
  try {
    const url = new URL(value.trim());
    return (url.protocol === 'https:' || url.protocol === 'http:') && ZAI_HOSTS.has(url.hostname.toLowerCase())
      ? `${url.protocol}//${url.host}`
      : null;
  } catch { return null; }
}

const groupKeys = (group: Record<string, unknown>): Record<string, unknown>[] => {
  for (const field of ['keys', 'api-key-entries'] as const) {
    if (Array.isArray(group[field]) && (group[field] as unknown[]).some(isRecord)) {
      return (group[field] as unknown[]).filter(isRecord);
    }
  }
  return [];
};

const isLegacyCodingUrl = (base: string) => zaiMonitorOrigin(base) !== null
  && /^\/api\/coding\/paas\/v4\/*$/i.test(new URL(base).pathname);

export const isZaiCodingPlanRecord = (record: Record<string, unknown>): boolean =>
  isLegacyCodingUrl(readString(record, 'base-url', 'baseUrl', 'base_url'))
  || groupKeys(record).some((key) => isLegacyCodingUrl(readString(key, 'base-url', 'baseUrl', 'base_url')));

export function isLegacyZaiCodingPlan(record: Record<string, unknown>): boolean {
  const groupBase = readString(record, 'base-url', 'baseUrl', 'base_url');
  const grouped = Array.isArray(record.keys) || Array.isArray(record['api-key-entries']);
  return (grouped ? groupKeys(record) : [record]).some((entry) => {
    const key = entry['api-key'] ?? entry.apiKey ?? entry.api_key;
    const hasKey = key == null
      ? normalizeAuthIndex(entry['auth-index'] ?? entry.authIndex ?? entry.auth_index)
      : typeof key === 'string' && key.trim();
    if (!hasKey || providerKeyIsDisabled(record, entry)) return false;
    const base = readString(entry, 'base-url', 'baseUrl', 'base_url') || groupBase;
    return isLegacyCodingUrl(base);
  });
}

const num = (v: unknown): number | null => {
  if (typeof v === 'number') return Number.isFinite(v) ? v : null;
  if (typeof v !== 'string' || !v.trim()) return null;
  const parsed = Number(v);
  return Number.isFinite(parsed) ? parsed : null;
};
const intCode = (v: unknown): number | null => { const n = num(v); return n === null ? null : Math.trunc(n); };
const parseBody = (v: unknown): unknown => { if (typeof v !== 'string') return v; try { return JSON.parse(v); } catch { return v; } };
const envelope = (p: unknown): Record<string, unknown> | null => { const parsed = parseBody(p); return isRecord(parsed) ? parsed : null; };
const quotaData = (p: unknown): Record<string, unknown> | null => {
  const body = envelope(p);
  return !body ? null : isRecord(body.data) ? body.data : Array.isArray(body.limits) ? body : null;
};
const quotaSucceeded = (p: unknown): boolean => {
  const body = envelope(p);
  if (!body) return false;
  if (!('success' in body) && !('code' in body) && quotaData(p)) return true;
  return body.success === true && intCode(body.code) === 200;
};

const windowSeconds = (unit: number | null, n: number | null): number | null =>
  unit === 3 ? (n !== null && n > 0 ? n : 5) * 3_600 : unit === 6 ? 604_800 : null;

export function zaiQuotaRows(payload: unknown, locale: AppLocale = getCurrentLocale()): QuotaRow[] {
  const data = quotaData(payload);
  const indexed = (data && Array.isArray(data.limits) ? data.limits : [])
    .flatMap((item, index) => (isRecord(item) ? [{ item, index }] : []))
    .sort((a, b) => {
      const sa = windowSeconds(intCode(a.item.unit), num(a.item.number));
      const sb = windowSeconds(intCode(b.item.unit), num(b.item.number));
      if (sa !== sb) return sa === null ? 1 : sb === null ? -1 : sa - sb;
      return (num(a.item.nextResetTime) ?? 0) - (num(b.item.nextResetTime) ?? 0) || a.index - b.index;
    });
  const text = (k: Parameters<typeof translate>[1], v?: Parameters<typeof translate>[2]) => zaiText(k, v, locale);
  return indexed.flatMap(({ item, index }): QuotaRow[] => {
    const allowance = num(item.usage);
    const consumed = num(item.currentValue);
    const remaining = num(item.remaining);
    const used = num(item.percentage);
    const remainingPercent = allowance !== null && allowance > 0 && (remaining !== null || consumed !== null)
      ? Math.max(0, Math.min(100, ((remaining ?? Math.max(0, allowance - (consumed ?? 0))) / allowance) * 100))
      : used === null ? null : Math.max(0, Math.min(100, 100 - Math.max(0, Math.min(100, used))));
    if (remainingPercent === null && allowance === null) return [];
    const type = readString(item, 'type').toUpperCase();
    const unit = intCode(item.unit);
    const seconds = windowSeconds(unit, num(item.number));
    const duration = seconds === null ? ''
      : seconds % 604_800 === 0 ? text('quota.service.duration.days', { count: seconds / 86_400 })
      : seconds % 3_600 === 0 ? text('quota.service.duration.hours', { count: seconds / 3_600 }) : '';
    const label = type === 'TIME_LIMIT' ? text('quota.service.zai.mcp')
      : seconds === 18000 ? text('quota.service.limit.fiveHours')
      : unit === 6 ? text('quota.service.weekly')
      : duration ? text('quota.service.limit.duration', { duration })
      : text('quota.service.limit.numbered', { index: index + 1 });
    const resetAtMs = num(item.nextResetTime);
    const counts = allowance === null ? '' : `${consumed ?? (remaining !== null ? allowance - remaining : 0)} / ${allowance}`;
    const tools = type === 'TIME_LIMIT' && Array.isArray(item.usageDetails)
      ? item.usageDetails.flatMap((d) => {
        if (!isRecord(d)) return [];
        const name = readString(d, 'modelCode', 'model_code', 'model');
        const usage = num(d.usage);
        return name && usage !== null ? [`${name} ${usage}`] : [];
      }).slice(0, 6).join(', ')
      : '';
    const detail = [counts, tools].filter(Boolean).join(' · ') || undefined;
    return [{ label, remainingPercent, ...(seconds && type !== 'TIME_LIMIT' ? { durationSeconds: seconds } : {}), ...(resetAtMs !== null && resetAtMs > 0 ? { resetAtMs } : {}), ...(detail ? { detail } : {}) }];
  });
}

export function zaiPlanFromPayloads(quotaPayload: unknown, subscriptionPayload: unknown): string | undefined {
  const sub = envelope(subscriptionPayload);
  const first = sub && Array.isArray(sub.data) ? sub.data.find(isRecord) : undefined;
  return (first ? readString(first, 'productName', 'product_name') : '') || readString(quotaData(quotaPayload) ?? {}, 'level') || undefined;
}

const requestJson = async (authIndex: string, url: string): Promise<unknown> => {
  const response = await managementApi.post<Record<string, unknown>>('/requests/api-call', {
    authIndex,
    method: 'GET',
    url,
    header: { Authorization: 'Bearer $TOKEN$', Accept: 'application/json' },
  });
  const status = Number(response.status_code ?? response.statusCode ?? 0);
  if (status < 200 || status >= 300) {
    const error = new Error(apiCallErrorMessage(response)) as Error & { statusCode?: number };
    if (Number.isInteger(status) && status >= 100 && status <= 599) error.statusCode = status;
    throw error;
  }
  return parseBody(response.body ?? response.bodyText);
};

const assertCurrent = (generation: number, locale: AppLocale) => {
  if (captureQuotaCacheGeneration() !== generation) throw new Error(zaiText('quota.service.zai.staleRequest', undefined, locale));
};

async function resolveZaiOrigin(file: AuthFile, generation: number, locale: AppLocale): Promise<string> {
  const direct = zaiMonitorOrigin(readString(file, 'base_url', 'base-url', 'baseUrl'));
  if (direct) return direct;
  const runtimeOnly = file.runtimeOnly === true || file.runtimeOnly === 'true' || file.runtime_only === true || file.runtime_only === 'true';
  const name = readString(file, 'name');
  if (!runtimeOnly && name) {
    try {
      const downloaded = parseBody(await managementApi.get('/credentials/download', { name }));
      assertCurrent(generation, locale);
      if (isRecord(downloaded)) {
        const origin = zaiMonitorOrigin(readString(downloaded, 'base_url', 'base-url', 'baseUrl'));
        if (origin) return origin;
      }
    } catch (error) {
      assertCurrent(generation, locale);
      if (error instanceof Error && error.message === zaiText('quota.service.zai.staleRequest', undefined, locale)) throw error;
    }
  }
  return ZAI_DEFAULT_ORIGIN;
}

export async function callZaiQuota(file: AuthFile, locale: AppLocale = getCurrentLocale()): Promise<{ payload: unknown; plan?: string }> {
  const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
  if (!authIndex) throw new Error(zaiText('quota.service.error.missingAuthIndex', undefined, locale));
  const generation = captureQuotaCacheGeneration();
  const origin = await resolveZaiOrigin(file, generation, locale);
  assertCurrent(generation, locale);
  const payload = await requestJson(authIndex, `${origin}${ZAI_QUOTA_PATH}`);
  assertCurrent(generation, locale);
  if (!quotaSucceeded(payload)) {
    const body = envelope(payload);
    const message = (body ? readString(body, 'msg', 'message') : '') || zaiText('quota.service.zai.invalidResponse', undefined, locale);
    throw new Error(zaiText('quota.service.zai.rejected', { message }, locale));
  }
  if (!zaiQuotaRows(payload, locale).length) throw new Error(zaiText('quota.service.zai.empty', undefined, locale));
  let plan = readString(quotaData(payload) ?? {}, 'level') || undefined;
  try {
    const subscription = await requestJson(authIndex, `${origin}${ZAI_SUBSCRIPTION_PATH}`);
    assertCurrent(generation, locale);
    if (quotaSucceeded(subscription)) plan = zaiPlanFromPayloads(payload, subscription) ?? plan;
  } catch (error) {
    assertCurrent(generation, locale);
    if (error instanceof Error && error.message === zaiText('quota.service.zai.staleRequest', undefined, locale)) throw error;
  }
  return { payload, plan };
}

export function zaiCodingPlanFilesFromGroups(groupsByFamily: Record<string, unknown>): AuthFile[] {
  const files: AuthFile[] = [];
  for (const family of CONFIG_FAMILIES) {
    const groups = groupsByFamily[family];
    if (!Array.isArray(groups)) continue;
    for (const group of groups) {
      if (!isRecord(group) || group.disabled === true) continue;
      const groupBase = readString(group, 'base-url', 'baseUrl', 'base_url');
      const keys = groupKeys(group);
      const entries = keys.length ? keys : [group];
      const matched = entries.flatMap((key) => {
        const keyBase = readString(key, 'base-url', 'baseUrl', 'base_url');
        const base = keyBase || groupBase;
        if (family === 'codex' && !isZaiResponsesBaseUrl(base)) return [];
        const origin = zaiMonitorOrigin(base);
        if (!origin || providerKeyIsDisabled(group, key)) return [];
        const authIndex = normalizeAuthIndex(key.auth_index ?? key.authIndex ?? key['auth-index']);
        return authIndex ? [{ origin, authIndex }] : [];
      });
      const groupName = readString(group, 'name') || 'z.ai';
      matched.forEach((entry, index) => {
        files.push({
          name: matched.length > 1 ? `${groupName} · ${index + 1}` : groupName,
          provider: 'zai',
          type: 'zai',
          auth_index: entry.authIndex,
          base_url: entry.origin,
          label: groupName,
          runtime_only: true,
          source: `config:${family}`,
        });
      });
    }
  }
  return files;
}

export async function loadZaiCodingPlanFiles(api: Pick<typeof managementApi, 'get'> = managementApi): Promise<AuthFile[]> {
  const groupsByFamily: Record<string, unknown> = {};
  await Promise.all(CONFIG_FAMILIES.map(async (family) => {
    try { groupsByFamily[family] = await api.get(`/config/api-keys/${family}`); } catch { groupsByFamily[family] = []; }
  }));
  return zaiCodingPlanFilesFromGroups(groupsByFamily);
}
