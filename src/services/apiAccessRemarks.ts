import { isRecord, readString } from './managementApi';
import { cleanProviderGroup, providerGroupIdentity, providerGroupKeys } from './providerGroups';
import { normalizeProviderModels } from './providerModels';
import { invokeCoreSetting as invoke } from './coreSettings';

export type ProviderSection =
  | 'gemini-api-key' | 'interactions-api-key' | 'vertex-api-key' | 'xai-api-key'
  | 'meta-api-key' | 'codex-api-key' | 'claude-api-key' | 'openai-compatibility';

export type ApiAccessRemarkLocator = { providerName: string; baseUrl: string; apiKeys: string[]; configIdentity?: string };
export type ApiAccessRemarkQuery = ApiAccessRemarkLocator & { providerSection: ProviderSection };

export const resolveApiAccessRemarks = (args: { queries: ApiAccessRemarkQuery[] }) =>
  invoke<(string | null)[]>('resolve_api_access_remarks', args);

export const saveApiAccessRemark = (args: {
  update: { providerSection: ProviderSection; previousRecords: ApiAccessRemarkLocator[]; records: ApiAccessRemarkLocator[]; allRecords: ApiAccessRemarkLocator[]; remark: string }
    | { providerSection: ProviderSection; moves: [ApiAccessRemarkLocator, ApiAccessRemarkLocator][] };
}) => invoke<void>('save_api_access_remark', args);

export const providerRemarkIdentity = (section: ProviderSection, locator: ApiAccessRemarkLocator) =>
  JSON.stringify([section, locator.providerName, locator.baseUrl, locator.apiKeys, locator.configIdentity ?? '']);

const normalizeProviderIdentity = (value: unknown): unknown => {
  if (value == null || value === '') return undefined;
  if (Array.isArray(value)) return value.length ? value.map(normalizeProviderIdentity) : undefined;
  if (isRecord(value)) {
    const entries = Object.keys(value).sort().flatMap((k) => { const n = normalizeProviderIdentity(value[k]); return n === undefined ? [] : [[k, n]]; });
    return entries.length ? Object.fromEntries(entries) : undefined;
  }
  return value;
};

export const stripResponseFields = (record: Record<string, unknown>) => {
  if (Array.isArray(record.keys)) return cleanProviderGroup(record);
  const next = normalizeProviderModels(record);
  for (const k of ['test-model', 'testModel', 'auth-index', 'authIndex', 'auth_index']) delete next[k];
  if (Array.isArray(next['api-key-entries'])) {
    next['api-key-entries'] = next['api-key-entries'].filter(isRecord).map((entry) => {
      const clean = { ...entry }; delete clean['auth-index']; delete clean.authIndex; delete clean.auth_index; return clean;
    });
  }
  return next;
};

export const providerConfigIdentity = (record: Record<string, unknown>) => {
  if (Array.isArray(record.keys)) return providerGroupIdentity(record);
  const config = stripResponseFields(record);
  if (config.priority === 0) delete config.priority;
  if (config.websockets === false) delete config.websockets;
  if (config.disabled === false) delete config.disabled;
  return JSON.stringify(normalizeProviderIdentity(config) ?? {});
};

const providerRemarkConfigIdentity = (record: Record<string, unknown>) => {
  const config = stripResponseFields(record);
  for (const k of ['name', 'api-key', 'apiKey', 'api-key-entries', 'keys', 'base-url', 'baseUrl', 'disabled']) delete config[k];
  if (Array.isArray(config['excluded-models'])) config['excluded-models'] = config['excluded-models'].filter((m) => String(m).trim() !== '*');
  return providerConfigIdentity(config);
};

export const apiAccessRemarkLocatorFromRecord = (section: ProviderSection, record: Record<string, unknown>): ApiAccessRemarkLocator => {
  const entries = Array.isArray(record.keys) ? providerGroupKeys(record)
    : section === 'openai-compatibility' && Array.isArray(record['api-key-entries']) ? record['api-key-entries'].filter(isRecord) : [];
  const keys = entries.length ? entries : [record];
  return {
    providerName: readString(record, 'name'), baseUrl: readString(record, 'base-url', 'baseUrl'),
    apiKeys: keys.map(key => readString(key, 'api-key', 'apiKey')).filter(Boolean),
    configIdentity: providerRemarkConfigIdentity(record),
  };
};

type RemarkEntry = { section: ProviderSection; record: Record<string, unknown>; source?: { group: Record<string, unknown> } };
export const apiAccessRemarkLocatorFromRow = (row: RemarkEntry) => apiAccessRemarkLocatorFromRecord(row.section, row.record);
export const entryRemarkQueries = (row: RemarkEntry): ApiAccessRemarkQuery[] => [
  { providerSection: row.section, ...apiAccessRemarkLocatorFromRow(row) },
  { providerSection: row.section, ...apiAccessRemarkLocatorFromRecord(row.section, row.source?.group ?? row.record) },
];

export type RemarkResolver = (queries: ApiAccessRemarkQuery[]) => Promise<(string | null)[]>;

export async function resolveEntryRemarks(rows: RemarkEntry[], resolve: RemarkResolver = queries => resolveApiAccessRemarks({ queries })) {
  const results = await resolve(rows.flatMap(entryRemarkQueries));
  // An explicitly cleared entry must not inherit a group note.
  return rows.map((_, i) => results[i * 2] ?? results[i * 2 + 1] ?? null);
}
