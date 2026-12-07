import { onConnectionTargetChange, remoteTargetRevision } from './remoteCpa';
import { invoke } from './platform';
import { isRecord, managementApi } from './managementApi';

export type PluginConfigFieldType = 'string' | 'number' | 'integer' | 'boolean' | 'enum' | 'array' | 'object';
export interface PluginConfigField { name: string; type: PluginConfigFieldType | string; enumValues: string[]; description: string; }
export type PluginConfigObject = Record<string, unknown>;
export interface PluginMetadata { name: string; version: string; author: string; githubRepository: string; logo: string; configFields: PluginConfigField[]; }
export interface PluginMenu { path: string; menu: string; description: string; originalIndex?: number; }
export interface PluginOAuthProviderEntry { identifier: string; name: string; logo: string; }
export interface PluginListEntry {
  id: string; path: string; configured: boolean; registered: boolean; enabled: boolean; effectiveEnabled: boolean;
  supportsOAuth: boolean; oauthProvider?: string; oauthProviders?: string[]; oauthProviderEntries?: PluginOAuthProviderEntry[];
  supportsQuota: boolean; quotaProvider?: string; logo: string; configFields: PluginConfigField[]; menus: PluginMenu[]; metadata: PluginMetadata | null;
}
export interface PluginListResponse { pluginsEnabled: boolean; pluginsDir: string; plugins: PluginListEntry[]; }
export interface PluginDeleteResult { status: string; id: string; path: string; fileDeleted: boolean; configuredRemoved: boolean; restartRequired: boolean; }
export interface PluginStorePlatform { goos: string; goarch: string; }
export interface PluginStoreSourceError { sourceId: string; sourceName: string; sourceUrl: string; message: string; }
export interface PluginStoreEntry {
  storeId: string; sourceId: string; sourceName: string; sourceUrl: string; id: string; name: string; description: string;
  author: string; version: string; repository: string; installType: string; authRequired: boolean; authConfigured: boolean;
  platforms: PluginStorePlatform[]; logo: string; homepage: string; license: string; tags: string[];
  locales: Record<string, { name?: string; description?: string; author?: string; homepage?: string; license?: string; tags?: string[] }>;
  installed: boolean; installedVersion: string; installedSourceId: string; installSourceStatus: string; path: string;
  configured: boolean; registered: boolean; enabled: boolean; effectiveEnabled: boolean; updateAvailable: boolean;
}
export interface PluginStoreResponse { pluginsEnabled: boolean; pluginsDir: string; sourceErrors: PluginStoreSourceError[]; plugins: PluginStoreEntry[]; }
export interface PluginStoreInstallResult {
  status: string; sourceId: string; sourceName: string; sourceUrl: string; id: string; version: string;
  installType: string; path: string; pluginsEnabled: boolean; restartRequired: boolean;
}
export interface PluginSettings { enabled: boolean; dir: string; storeSources: string[]; storeAuth: Record<string, unknown>[]; }
export interface PluginStoreInstallOptions { signal?: AbortSignal; sourceId?: string; version?: string; }
export interface PluginConfigPatchOptions { nullMeansDelete?: boolean; removeKeys?: string[]; }

const text = (v: unknown): string => typeof v === 'string' ? v.trim() : '';
const records = (v: unknown): Record<string, unknown>[] => Array.isArray(v) ? v.filter(isRecord) : [];
const strings = (v: unknown): string[] => Array.isArray(v) ? v.map(text).filter(Boolean) : [];
const responseObject = (v: unknown, label: string): Record<string, unknown> => {
  if (!isRecord(v)) throw new Error(`Invalid ${label} response`);
  return v;
};
const providerKey = (v: unknown): string | undefined => {
  const k = text(v).toLowerCase().replace(/_/g, '-');
  return /^[a-z0-9-]+$/.test(k) ? k : undefined;
};

function parseLocales(value: unknown): PluginStoreEntry['locales'] {
  const result: PluginStoreEntry['locales'] = {};
  if (!isRecord(value)) return result;
  for (const [locale, entry] of Object.entries(value)) {
    if (!isRecord(entry)) continue;
    const parsed: PluginStoreEntry['locales'][string] = {};
    for (const f of ['name', 'description', 'author', 'homepage', 'license'] as const) {
      const val = text(entry[f]);
      if (val) parsed[f] = val;
    }
    const tags = strings(entry.tags);
    if (tags.length) parsed.tags = tags;
    if (Object.keys(parsed).length) result[locale] = parsed;
  }
  return result;
}

export function getPluginStoreLocalizedDescription(entry: PluginStoreEntry, locale: string): string {
  const keys = locale === 'zh-TW' ? ['zh-TW', 'zh-CN'] : locale.startsWith('zh') ? [locale, 'zh-CN'] : [locale];
  for (const k of keys) {
    const desc = entry.locales?.[k]?.description?.trim();
    if (desc) return desc;
  }
  return entry.description;
}

const parseConfigFields = (v: unknown): PluginConfigField[] =>
  records(v).filter(f => text(f.name)).map(f => ({
    name: text(f.name), type: text(f.type) || 'string', enumValues: strings(f.enum_values), description: text(f.description),
  }));

const parseMetadata = (v: unknown): PluginMetadata | null => !isRecord(v) ? null : {
  name: text(v.name), version: text(v.version), author: text(v.author),
  githubRepository: text(v.github_repository), logo: text(v.logo), configFields: parseConfigFields(v.config_fields),
};

export function normalizePluginList(value: unknown): PluginListResponse {
  const src = responseObject(value, 'plugin list');
  if (!Array.isArray(src.plugins)) throw new Error('Invalid plugin list response');
  return {
    pluginsEnabled: src.plugins_enabled === true,
    pluginsDir: text(src.plugins_dir) || 'plugins',
    plugins: records(src.plugins).filter(e => text(e.id)).map(e => {
      const info = parseMetadata(e.metadata);
      const fields = parseConfigFields(e.config_fields);
      return {
        id: text(e.id), path: text(e.path), configured: e.configured === true, registered: e.registered === true,
        enabled: e.enabled === true, effectiveEnabled: e.effective_enabled === true,
        supportsOAuth: e.supports_oauth === true, oauthProvider: providerKey(e.oauth_provider),
        oauthProviders: Array.isArray(e.oauth_providers) ? e.oauth_providers.map(providerKey).filter((p): p is string => Boolean(p)) : undefined,
        oauthProviderEntries: Array.isArray(e.oauth_provider_entries)
          ? e.oauth_provider_entries.flatMap(item => {
              const id = isRecord(item) ? providerKey(item.identifier) : undefined;
              return id ? [{ identifier: id, name: text((item as Record<string, unknown>).name) || id, logo: text((item as Record<string, unknown>).logo) }] : [];
            }) : undefined,
        supportsQuota: e.supports_quota === true, quotaProvider: providerKey(e.quota_provider),
        logo: text(e.logo) || info?.logo || '', configFields: fields.length ? fields : info?.configFields ?? [],
        menus: Array.isArray(e.menus) ? e.menus.flatMap((m, originalIndex) =>
          isRecord(m) && text(m.path) ? [{ path: text(m.path), menu: text(m.menu), description: text(m.description), originalIndex }] : []) : [],
        metadata: info,
      };
    }),
  };
}

export function normalizePluginStore(value: unknown): PluginStoreResponse {
  const src = responseObject(value, 'plugin store');
  if (!Array.isArray(src.plugins)) throw new Error('Invalid plugin store response');
  return {
    pluginsEnabled: src.plugins_enabled === true,
    pluginsDir: text(src.plugins_dir) || 'plugins',
    sourceErrors: records(src.source_errors).map(e => ({
      sourceId: text(e.source_id), sourceName: text(e.source_name), sourceUrl: text(e.source_url), message: text(e.message),
    })),
    plugins: records(src.plugins).filter(e => text(e.id)).map(e => ({
      storeId: text(e.store_id) || [text(e.source_id), text(e.id)].filter(Boolean).join('/'),
      sourceId: text(e.source_id), sourceName: text(e.source_name), sourceUrl: text(e.source_url),
      id: text(e.id), name: text(e.name), description: text(e.description), author: text(e.author),
      version: text(e.version), repository: text(e.repository), installType: text(e.install_type),
      authRequired: e.auth_required === true, authConfigured: e.auth_configured === true,
      platforms: records(e.platforms).map(p => ({ goos: text(p.goos), goarch: text(p.goarch) })),
      logo: text(e.logo), homepage: text(e.homepage), license: text(e.license), tags: strings(e.tags), locales: parseLocales(e.locales),
      installed: e.installed === true, installedVersion: text(e.installed_version),
      installedSourceId: text(e.installed_source_id), installSourceStatus: text(e.install_source_status),
      path: text(e.path), configured: e.configured === true, registered: e.registered === true,
      enabled: e.enabled === true, effectiveEnabled: e.effective_enabled === true, updateAvailable: e.update_available === true,
    })),
  };
}

function pluginPathID(id: string): string {
  const v = id.trim();
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(v)) throw new Error('Invalid plugin ID');
  return encodeURIComponent(v).replace(/\./g, '%2E');
}

async function getOptionalConfig(path: string): Promise<Record<string, unknown>> {
  try { return responseObject(await managementApi.get(path), 'plugin configuration'); }
  catch (err) {
    if ((err instanceof Error ? err.message : err) === 'Management API error (404): not_found') return {};
    throw err;
  }
}

export function mergePluginConfigPatch(
  current: PluginConfigObject, changes: PluginConfigObject, options: PluginConfigPatchOptions = {},
): PluginConfigObject {
  const entries = new Map(Object.entries(current));
  for (const [k, v] of Object.entries(changes)) {
    if (v === null && options.nullMeansDelete !== false) entries.delete(k);
    else entries.set(k, v);
  }
  for (const k of options.removeKeys ?? []) entries.delete(k);
  return Object.fromEntries(entries);
}

const PLUGIN_LIST_TTL_MS = 2_000;
let listGen = 0;
let listCache: { gen: number; at: number; data: PluginListResponse } | null = null;
let listInflight: { gen: number; promise: Promise<PluginListResponse> } | null = null;

export function invalidatePluginListCache(): void {
  listGen += 1;
  listCache = null;
  listInflight = null;
}

onConnectionTargetChange(invalidatePluginListCache);

const mutate = <T,>(promise: Promise<T>): Promise<T> => {
  invalidatePluginListCache();
  return promise.finally(invalidatePluginListCache);
};

export const pluginsApi = {
  list(options?: { force?: boolean }): Promise<PluginListResponse> {
    const force = options?.force === true;
    if (force) invalidatePluginListCache();
    const gen = listGen;
    if (!force && listCache && listCache.gen === gen && Date.now() - listCache.at < PLUGIN_LIST_TTL_MS) {
      return Promise.resolve(listCache.data);
    }
    if (!force && listInflight && listInflight.gen === gen) return listInflight.promise;
    const promise = managementApi.get('/plugins').then((raw) => {
      const data = normalizePluginList(raw);
      if (listGen === gen) listCache = { gen, at: Date.now(), data };
      return data;
    }).finally(() => {
      if (listInflight?.promise === promise) listInflight = null;
    });
    listInflight = { gen, promise };
    return promise;
  },

  updateEnabled: (id: string, enabled: boolean) =>
    mutate(managementApi.put(`/config/plugins/configs/${pluginPathID(id)}/enabled`, enabled)),

  async deletePlugin(id: string): Promise<PluginDeleteResult> {
    const path = `/plugins/${pluginPathID(id)}`;
    const value = responseObject(await mutate(managementApi.delete(path)), 'plugin deletion');
    return {
      status: text(value.status), id: text(value.id), path: text(value.path),
      fileDeleted: value.file_deleted === true, configuredRemoved: value.configured_removed === true,
      restartRequired: value.restart_required === true,
    };
  },

  getConfig: (id: string): Promise<PluginConfigObject> =>
    getOptionalConfig(`/config/plugins/configs/${pluginPathID(id)}`),

  putConfig: (id: string, config: PluginConfigObject) =>
    mutate(managementApi.put(`/config/plugins/configs/${pluginPathID(id)}`, config)),

  async patchConfig(id: string, changes: PluginConfigObject, options: PluginConfigPatchOptions = {}) {
    const current = await pluginsApi.getConfig(id);
    return pluginsApi.putConfig(id, mergePluginConfigPatch(current, changes, options));
  },

  async getSettings(): Promise<PluginSettings> {
    const v = await getOptionalConfig('/config/plugins');
    return { enabled: v.enabled === true, dir: text(v.dir) || 'plugins', storeSources: strings(v['store-sources']), storeAuth: records(v['store-auth']) };
  },

  updateSettings(changes: Partial<PluginSettings>) {
    const body: Record<string, unknown> = {};
    if (changes.enabled !== undefined) body.enabled = changes.enabled;
    if (changes.dir !== undefined) body.dir = changes.dir.trim() || 'plugins';
    if (changes.storeSources !== undefined) body['store-sources'] = changes.storeSources;
    if (changes.storeAuth !== undefined) body['store-auth'] = changes.storeAuth;
    return mutate(managementApi.patch('/config/plugins', body));
  },
};

export const pluginStoreApi = {
  list: async (): Promise<PluginStoreResponse> => normalizePluginStore(await managementApi.get('/plugins/store')),

  async install(id: string, options: PluginStoreInstallOptions = {}): Promise<PluginStoreInstallResult> {
    const encoded = pluginPathID(id);
    const source = options.sourceId?.trim();
    const version = options.version?.trim();
    const query = Object.fromEntries([...(source ? [['source', source]] : []), ...(version ? [['version', version]] : [])]);
    const targetRevision = remoteTargetRevision();
    const signal = options.signal;
    signal?.throwIfAborted();
    const requestId = signal ? await invoke<string>('prepare_management_request') : undefined;
    const cancel = () => { void invoke('cancel_management_request', { requestId }).catch(() => {}); };
    signal?.addEventListener('abort', cancel, { once: true });
    try {
      if (signal?.aborted) { cancel(); signal.throwIfAborted(); }
      const value = responseObject(await invoke<unknown>('management_request', {
        request: {
          requestId, targetRevision, method: 'POST', path: `/plugins/store/${encoded}/install`,
          query, body: version ? { version } : undefined, timeoutMs: 120_000,
        },
      }), 'plugin installation');
      signal?.throwIfAborted();
      invalidatePluginListCache();
      return {
        status: text(value.status), sourceId: text(value.source_id), sourceName: text(value.source_name),
        sourceUrl: text(value.source_url), id: text(value.id), version: text(value.version),
        installType: text(value.install_type), path: text(value.path),
        pluginsEnabled: value.plugins_enabled === true, restartRequired: value.restart_required === true,
      };
    } finally {
      signal?.removeEventListener('abort', cancel);
      if (requestId !== undefined) cancel();
    }
  },
};

export const getPluginSupport = (): Promise<boolean> =>
  invoke<boolean>('get_plugin_support', { targetRevision: remoteTargetRevision() });

export const installLocalPlugin = (source: string): Promise<string> =>
  mutate(invoke<string>('install_local_plugin', { source }));
