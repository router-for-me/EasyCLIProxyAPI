import { formatCachedNumber } from './intlCache';
import { isRecord, managementApi, normalizeAuthIndex, readString } from './managementApi';
import { pluginsApi, type PluginListEntry } from './plugins';
import { captureQuotaCacheGeneration } from './quotaCache';
import type { AuthFile, QuotaRow, QuotaState } from './quotaService';

export const credentialQuotaPlugin = (file: AuthFile): string =>
  file.supports_quota === false || file.supportsQuota === false ? '' : readString(file, 'quota_plugin_id', 'quotaPluginId');

export const supportsPluginCredentialQuota = (file: AuthFile): boolean => {
  const s = file.supportsQuota ?? file.supports_quota;
  return s === true || s === 'true' || s === '1';
};

const norm = (v: string | undefined) => (v ?? '').trim().toLowerCase().replace(/_/g, '-');

export function resolveQuotaPluginId(plugins: PluginListEntry[], provider: string): string | undefined {
  const target = norm(provider);
  if (!target) return undefined;
  const list = plugins.filter(p => p.registered && p.supportsQuota);
  return (list.find(p => norm(p.quotaProvider) === target)
    ?? list.find(p => norm(p.id) === target)
    ?? list.find(p => norm(p.oauthProvider) === target
      || p.oauthProviders?.some(x => norm(x) === target)
      || p.oauthProviderEntries?.some(e => norm(e.identifier) === target))
    ?? (list.length === 1 ? list[0] : undefined))?.id;
}

let pluginLookup: { generation: number; promise: Promise<PluginListEntry[]> } | undefined;
async function quotaPlugins(): Promise<PluginListEntry[]> {
  const generation = captureQuotaCacheGeneration();
  if (pluginLookup?.generation === generation) return pluginLookup.promise;
  const entry = { generation, promise: pluginsApi.list().then(r => r.plugins) };
  pluginLookup = entry;
  try { return await entry.promise; } finally { if (pluginLookup === entry) pluginLookup = undefined; }
}

export function parsePluginCredentialQuota(payload: unknown): QuotaState {
  if (!isRecord(payload)) throw new Error('Invalid plugin quota response');
  if (payload.groups !== undefined && !Array.isArray(payload.groups)) throw new Error('Invalid plugin quota groups');
  const rows: QuotaRow[] = [];
  for (const g of (payload.groups ?? []) as unknown[]) {
    if (!isRecord(g) || !Array.isArray(g.buckets)) continue;
    const label = readString(g, 'displayName', 'display_name');
    for (const b of g.buckets) {
      if (!isRecord(b)) continue;
      const frac = b.remainingFraction ?? b.remaining_fraction;
      const reset = readString(b, 'resetTime', 'reset_time');
      const resetAtMs = Date.parse(reset);
      rows.push({
        ...(/gemini|claude|gpt|argon/i.test(label) ? { groupLabel: label, windowLabel: readString(b, 'window') } : {}),
        label: [label, readString(b, 'window')].filter(Boolean).join(' · ') || 'Quota',
        remainingPercent: typeof frac === 'number' && Number.isFinite(frac) ? Math.min(100, Math.max(0, frac * 100)) : null,
        ...(reset ? { reset } : {}), ...(Number.isFinite(resetAtMs) ? { resetAtMs } : {}),
        detail: readString(b, 'description') || undefined,
      });
    }
  }
  for (const m of Array.isArray(payload.summary) ? payload.summary : []) {
    if (!isRecord(m) || typeof m.value !== 'number' || !Number.isFinite(m.value)) continue;
    let detail = String(m.value);
    if (m.format === 'currency' && typeof m.currency === 'string') {
      try { detail = formatCachedNumber(undefined, m.value, { style: 'currency', currency: m.currency }); } catch { /* retain numeric */ }
    } else if (typeof m.unit === 'string') detail += ` ${m.unit}`;
    rows.push({ excludeLocalUsage: true, label: readString(m, 'label', 'key'), remainingPercent: null, detail });
  }
  const offset = payload.serverTimeOffsetMs ?? payload.server_time_offset_ms;
  return {
    status: 'success', rows, plan: readString(payload.subscription, 'plan', 'tierName', 'tier_name') || undefined,
    ...(typeof offset === 'number' && Number.isFinite(offset) ? { serverTimeOffsetMs: offset } : {}), fetchedAt: Date.now(),
  };
}

export async function loadPluginCredentialQuota(file: AuthFile): Promise<QuotaState> {
  try {
    const gen = captureQuotaCacheGeneration();
    let plugin = credentialQuotaPlugin(file);
    if (!plugin && supportsPluginCredentialQuota(file)) {
      const provider = readString(file, 'quotaProvider', 'quota_provider');
      if (!provider) throw new Error('This credential has no supported plugin quota route');
      plugin = resolveQuotaPluginId(await quotaPlugins(), provider) ?? '';
    }
    if (gen !== captureQuotaCacheGeneration()) throw new Error('Connection changed during quota lookup');
    const authIndex = normalizeAuthIndex(file.auth_index ?? file.authIndex);
    if (!plugin || !authIndex || file.disabled === true) throw new Error('Plugin quota is unavailable for this credential');
    return parsePluginCredentialQuota(await managementApi.post(`/plugins/${encodeURIComponent(plugin)}/quota`, { auth_index: authIndex }));
  } catch (reason) {
    const code = reason && typeof reason === 'object'
      ? (reason as { statusCode?: unknown; status_code?: unknown }).statusCode ?? (reason as { status_code?: unknown }).status_code : undefined;
    const errorStatus = typeof code === 'number' && Number.isInteger(code) && code >= 100 && code <= 599 ? code : undefined;
    return {
      status: 'error', rows: [], error: reason instanceof Error ? reason.message : String(reason),
      ...(errorStatus !== undefined ? { errorStatus } : {}), failedAtMs: Date.now(),
    };
  }
}
