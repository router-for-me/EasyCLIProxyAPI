import { invokeUsage } from './usage';
import {
  buildUsageRangeQuery,
  loadUsageRangeSelection,
  type UsageRangeSelection,
} from './usageRange';
import { remoteTargetRevision } from './remoteCpa';
import { invoke } from './platform';
import { dedupeAuthFiles, isOAuthCredentialFile } from './authFiles';
import { authFileHealth, normalizeAuthFileCooldowns } from './authFileHealth';
import type { CoreHealthModel } from './coreHealthCheck';
import { isRecord, managementApi, readBoolean, readString } from './managementApi';
import { modelMatchesRule } from './oauthModels';
import { effectiveProviderKey, providerGroupKeys, providerKeyIsDisabled } from './providerGroups';

export type HomeUsageSummary = {
  totalRequests: number;
  successCount: number;
  failureCount: number;
  canceledCount: number;
  successRate: number | null;
};

export type HomeCredentialSummary = {
  total: number;
  available: number;
  unavailable: number;
  unknown: number;
};

export type HomeOverviewMetric = 'usage' | 'credentials' | 'providerKeys' | 'models';

export type HomeOverviewSnapshot = {
  usage: HomeUsageSummary | null;
  credentials: HomeCredentialSummary | null;
  providerKeys: number | null;
  models: CoreHealthModel[] | null;
  errors: Partial<Record<HomeOverviewMetric, string>>;
};

export function summarizeHomeUsage(payload: unknown): HomeUsageSummary {
  if (!isRecord(payload)) throw new Error('Invalid usage overview response');
  const count = (key: string): number => {
    const value = payload[key];
    if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0) {
      throw new Error('Invalid usage overview response');
    }
    return value;
  };
  const totalRequests = count('totalRequests');
  const successCount = count('successCount');
  const failureCount = count('failureCount');
  const canceledCount = count('canceledCount');
  const completed = successCount + failureCount;
  if (completed + canceledCount > totalRequests) throw new Error('Invalid usage overview response');
  return {
    totalRequests, successCount, failureCount, canceledCount,
    // Canceled requests do not indicate provider failure. With no completed
    // requests there is no measured success rate, including an empty window.
    successRate: completed > 0 ? successCount / completed * 100 : null,
  };
}

export function summarizeHomeCredentials(payload: unknown): HomeCredentialSummary {
  if (!isRecord(payload) || !Array.isArray(payload.files) || !payload.files.every(isRecord)) {
    throw new Error('Invalid credential list response');
  }
  const files = dedupeAuthFiles(payload.files).filter(isOAuthCredentialFile);
  const summary: HomeCredentialSummary = { total: files.length, available: 0, unavailable: 0, unknown: 0 };
  for (const file of files) {
    const health = authFileHealth(file);
    const cooldowns = normalizeAuthFileCooldowns(file.cooldowns, 0);
    if (health.disabled || readBoolean(file, 'unavailable')
      || cooldowns?.records?.some((entry) => entry.scope === 'credential')) {
      summary.unavailable += 1;
    } else if (health.tone === 'success' && cooldowns?.records !== null) {
      summary.available += 1;
    } else {
      // A model-specific error is not evidence that the whole credential has
      // stopped participating; incomplete/refreshing states remain unknown.
      summary.unknown += 1;
    }
  }
  return summary;
}

// Takes only the raw v8 /config/api-keys subtree. Access keys for clients live
// under /config/access/api-keys and must never contribute to this count.
export function countHomeProviderKeys(payload: unknown): number {
  if (!isRecord(payload)) throw new Error('Invalid provider key configuration response');
  let count = 0;
  for (const groups of Object.values(payload)) {
    if (!Array.isArray(groups) || !groups.every(isRecord)) {
      throw new Error('Invalid provider key configuration response');
    }
    for (const group of groups) {
      if (group.keys === undefined || group.keys === null) continue;
      if (!Array.isArray(group.keys) || !group.keys.every(isRecord)) {
        throw new Error('Invalid provider key configuration response');
      }
      count += group.keys.filter((key) => typeof key['api-key'] === 'string' && key['api-key'].trim()).length;
    }
  }
  return count;
}

export function normalizeHomeModels(payload: unknown): CoreHealthModel[] {
  if (!Array.isArray(payload)) throw new Error('Invalid core model list response');
  const models = new Map<string, CoreHealthModel>();
  for (const item of payload) {
    if (!isRecord(item) || typeof item.name !== 'string' || !item.name.trim()) {
      throw new Error('Invalid core model list response');
    }
    const name = item.name.trim();
    if (models.has(name)) continue;
    const displayName = readString(item, 'displayName');
    models.set(name, { name, ...(displayName ? { displayName } : {}) });
  }
  return [...models.values()];
}

// 后台轮询刷新模型列表时保留已有模型的展示顺序，避免内核映射迭代顺序变化引发列表抖动
export function reconcileHomeModels(
  previous: CoreHealthModel[] | null | undefined,
  next: CoreHealthModel[] | null,
): CoreHealthModel[] | null {
  if (!previous || !next) return next;
  const nextByName = new Map(next.map((model) => [model.name, model]));
  const merged: CoreHealthModel[] = [];
  for (const model of previous) {
    const updated = nextByName.get(model.name);
    if (!updated) continue;
    merged.push(updated);
    nextByName.delete(model.name);
  }
  for (const model of nextByName.values()) {
    merged.push(model);
  }
  if (
    merged.length === previous.length
    && merged.every((model, index) => (
      model.name === previous[index]?.name
      && (model.displayName ?? '') === (previous[index]?.displayName ?? '')
    ))
  ) {
    return previous;
  }
  return merged;
}

const isMissingConfigNode = (error: unknown): boolean =>
  (error instanceof Error ? error.message : error) === 'Management API error (404): not_found';

async function loadProviderConfig(): Promise<unknown> {
  try {
    return await managementApi.get('/config/api-keys');
  } catch (error) {
    // The config accessor reports an omitted optional node with this exact
    // response. Endpoint/authentication/connectivity errors stay unknown.
    if (isMissingConfigNode(error)) return {};
    throw error;
  }
}

function configuredModelRoutes(payload: unknown) {
  if (!isRecord(payload)) return [];
  return Object.entries(payload).flatMap(([provider, groups]) => {
    if (!Array.isArray(groups)) return [];
    return groups.filter(isRecord).flatMap((group) => {
      if (readBoolean(group, 'disabled')) return [];
      const keys = providerGroupKeys(group);
      const routes = keys.length === 0 && provider === 'openai-compatibility'
        ? [group]
        : keys.filter((key) => readString(key, 'api-key').trim() && !providerKeyIsDisabled(group, key))
          .map((key) => effectiveProviderKey(group, key));
      return routes.flatMap((route) => {
        const exclusions = Array.isArray(route['excluded-models'])
          ? route['excluded-models'].filter((rule): rule is string => typeof rule === 'string')
          : [];
        if (!Array.isArray(route.models)) return [];
        const prefix = readString(route, 'prefix').trim();
        return route.models.flatMap((entry) => {
          const source = typeof entry === 'string' ? entry.trim() : isRecord(entry) ? readString(entry, 'name').trim() : '';
          const name = (isRecord(entry) ? readString(entry, 'alias').trim() : '') || source;
          if (!source || exclusions.some((rule) => modelMatchesRule(source, rule) || modelMatchesRule(name, rule))) return [];
          const displayName = isRecord(entry) ? readString(entry, 'display-name', 'displayName').trim() : '';
          return [{ name, prefix, ...(displayName ? { displayName } : {}) }];
        });
      });
    });
  });
}

async function loadHomeModels(
  targetRevision: number | undefined,
  credentials: Promise<unknown>,
  providerConfig: Promise<unknown>,
): Promise<CoreHealthModel[]> {
  const readCatalog = (path: string, query?: Record<string, string>) =>
    invoke<unknown>('management_request', {
      request: { targetRevision, method: 'GET', path, query, timeoutMs: 2000 },
    }).catch(() => null);

  const [available, files, configured] = await Promise.all([
    invoke<unknown>('get_core_models', { targetRevision }).then(normalizeHomeModels),
    credentials.catch(() => null),
    providerConfig.catch(() => null).then(configuredModelRoutes),
  ]);
  const models = new Map(available.map((model) => [model.name, model]));
  const add = (name: string, displayName?: string) => {
    if (!name || models.has(name)) return;
    models.set(name, { name, ...(displayName && displayName !== name ? { displayName } : {}) });
  };
  const forcePrefix = configured.some((model) => model.prefix)
    ? await invoke<unknown>('management_request', {
      request: { targetRevision, method: 'GET', path: '/config/routing/force-model-prefix', timeoutMs: 2000 },
    }).catch((error) => (isMissingConfigNode(error) ? false : null))
    : false;
  for (const { name, prefix, displayName } of configured) {
    if (!prefix || forcePrefix === false || prefix === name) add(name, displayName);
    if (prefix) add(`${prefix}/${name}`, displayName);
  }
  if (!isRecord(files) || !Array.isArray(files.files)) return [...models.values()];
  const names = [...new Set(files.files.filter(isRecord)
    .filter((file) => !authFileHealth(file).disabled)
    .map((file) => readString(file, 'name').trim())
    .filter(Boolean))];
  for (let offset = 0; offset < names.length; offset += 6) {
    const catalogs = await Promise.all(names.slice(offset, offset + 6)
      .map((name) => readCatalog('/credentials/models', { name })));
    for (const catalog of catalogs) {
      if (!isRecord(catalog) || !Array.isArray(catalog.models)) continue;
      for (const model of catalog.models.filter(isRecord)) {
        add(readString(model, 'id', 'name').trim(), readString(model, 'display_name', 'displayName').trim());
      }
    }
  }
  return [...models.values()];
}

/** 按指定（或当前已保存的使用记录）时间范围查询首页用量摘要 */
export async function loadHomeUsage(
  nowMs = Date.now(),
  usageRange: UsageRangeSelection = loadUsageRangeSelection(),
): Promise<HomeUsageSummary> {
  const query = buildUsageRangeQuery(usageRange, nowMs);
  return summarizeHomeUsage(await invokeUsage<unknown>('get_usage_overview', { query }));
}

export async function loadHomeOverview(
  coreReady: boolean,
  nowMs = Date.now(),
  usageRange: UsageRangeSelection = loadUsageRangeSelection(),
): Promise<HomeOverviewSnapshot> {
  const targetRevision = remoteTargetRevision();
  const credentialFiles = coreReady ? managementApi.get('/credentials') : Promise.resolve(null);
  const providerConfig = coreReady ? loadProviderConfig() : Promise.resolve(null);
  const [usage, credentials, providerKeys, models] = await Promise.allSettled([
    // Usage is stored locally and remains meaningful while the core is stopped.
    loadHomeUsage(nowMs, usageRange),
    coreReady ? credentialFiles.then(summarizeHomeCredentials) : Promise.resolve(null),
    coreReady ? providerConfig.then(countHomeProviderKeys) : Promise.resolve(null),
    coreReady ? loadHomeModels(targetRevision, credentialFiles, providerConfig) : Promise.resolve(null),
  ]);
  const errors: HomeOverviewSnapshot['errors'] = {};
  const result = <T>(key: HomeOverviewMetric, settled: PromiseSettledResult<T>): T | null => {
    if (settled.status === 'fulfilled') return settled.value;
    errors[key] = settled.reason instanceof Error ? settled.reason.message : String(settled.reason);
    return null;
  };
  return {
    usage: result('usage', usage),
    credentials: result('credentials', credentials),
    providerKeys: result('providerKeys', providerKeys),
    models: result('models', models),
    errors,
  };
}
