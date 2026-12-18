import { isRecord, managementApi, readString, type ManagementJson } from './managementApi';
import { providerEntries } from './providerEntries';
import { cleanProviderGroup } from './providerGroups';
import { apiAccessRemarkLocatorFromRecord, providerRemarkIdentity, resolveEntryRemarks, saveApiAccessRemark, type ApiAccessRemarkLocator, type RemarkResolver, type ProviderSection } from './apiAccessRemarks';
import { getCurrentLocale, translate } from '../i18n';

export const routingFamilies = ['codex', 'claude', 'gemini', 'interactions', 'vertex', 'xai', 'meta', 'openai-compatibility'] as const;
export const routingSettingPaths = {
  strategy: 'strategy', session_affinity: 'session-affinity', session_affinity_ttl: 'session-affinity-ttl',
  request_retry: 'retry/request-retry', max_retry_credentials: 'retry/max-retry-credentials',
  max_retry_interval: 'retry/max-retry-interval', disable_cooling: 'cooldown/disable-cooling',
  transient_error_cooldown_seconds: 'cooldown/transient-error-cooldown-seconds',
} as const;
export type RoutingSettings = {
  strategy: 'round-robin' | 'weighted-round-robin' | 'fill-first';
  session_affinity: boolean; session_affinity_ttl: string;
  request_retry: number; max_retry_credentials: number; max_retry_interval: number;
  disable_cooling: boolean; transient_error_cooldown_seconds: number;
};
export type RoutingMember = {
  key: string; name: string; family: string; priority: number; weights: (number | null)[];
  disabled: boolean; unavailable: boolean; runtimeOnly: boolean;
  kind?: 'provider' | 'credential'; keyCount?: number; prefix?: string;
  familyIndex?: number; groupIndex?: number; keyIndex?: number; credentialName?: string;
  remark?: string;
};
export type RoutingBoard = {
  revision: string; settings: RoutingSettings; members: RoutingMember[]; partial: string[];
  groups: Record<string, Record<string, unknown>[]>;
};
export type RoutingPlan = Pick<RoutingBoard, 'revision' | 'settings' | 'members'>;
type RoutingApi = Pick<typeof managementApi, 'get' | 'put' | 'patch'>;
const number = (value: unknown) => Number.isSafeInteger(value) ? value as number : 0;
const weight = (value: unknown) => value == null ? null : number(value);
const canonical = (value: unknown): string => JSON.stringify(value, (_key, item) =>
  isRecord(item) ? Object.fromEntries(Object.keys(item).sort().map(key => [key, item[key]])) : item);
const message = (key: 'conflict' | 'invalid' | 'partial' | 'writeFailed') => translate(getCurrentLocale(), `routing.${key}`);

export type { RemarkResolver } from './apiAccessRemarks';
const providerSection = (family: string): ProviderSection =>
  (family === 'openai-compatibility' ? family : `${family}-api-key`) as ProviderSection;

const SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

function sha256HexSync(bytes: Uint8Array): string {
  const bitLen = bytes.length * 8;
  const paddedLen = (((bytes.length + 9 + 63) >> 6) << 6);
  const buf = new Uint8Array(paddedLen);
  buf.set(bytes);
  buf[bytes.length] = 0x80;
  const view = new DataView(buf.buffer);
  view.setUint32(paddedLen - 8, Math.floor(bitLen / 0x100000000), false);
  view.setUint32(paddedLen - 4, bitLen >>> 0, false);

  let h0 = 0x6a09e667;
  let h1 = 0xbb67ae85;
  let h2 = 0x3c6ef372;
  let h3 = 0xa54ff53a;
  let h4 = 0x510e527f;
  let h5 = 0x9b05688c;
  let h6 = 0x1f83d9ab;
  let h7 = 0x5be0cd19;
  const w = new Uint32Array(64);

  for (let offset = 0; offset < paddedLen; offset += 64) {
    for (let i = 0; i < 16; i += 1) {
      w[i] = view.getUint32(offset + i * 4, false);
    }
    for (let i = 16; i < 64; i += 1) {
      const s0 = ((w[i - 15] >>> 7) | (w[i - 15] << 25)) ^ ((w[i - 15] >>> 18) | (w[i - 15] << 14)) ^ (w[i - 15] >>> 3);
      const s1 = ((w[i - 2] >>> 17) | (w[i - 2] << 15)) ^ ((w[i - 2] >>> 19) | (w[i - 2] << 13)) ^ (w[i - 2] >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
    }
    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    let f = h5;
    let g = h6;
    let h = h7;
    for (let i = 0; i < 64; i += 1) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const temp1 = (h + S1 + ch + SHA256_K[i] + w[i]) >>> 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const temp2 = (S0 + maj) >>> 0;
      h = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }
    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
    h5 = (h5 + f) >>> 0;
    h6 = (h6 + g) >>> 0;
    h7 = (h7 + h) >>> 0;
  }

  return [h0, h1, h2, h3, h4, h5, h6, h7]
    .map(word => word.toString(16).padStart(8, '0'))
    .join('');
}

async function digestSha256Hex(input: string): Promise<string> {
  const bytes = new TextEncoder().encode(input);
  const subtle = globalThis.crypto?.subtle;
  if (subtle && typeof subtle.digest === 'function') {
    const hash = await subtle.digest('SHA-256', bytes);
    return Array.from(new Uint8Array(hash))
      .map(byte => byte.toString(16).padStart(2, '0'))
      .join('');
  }
  return sha256HexSync(bytes);
}

export async function readRoutingBoard(
  api: RoutingApi = managementApi,
  remarkResolver?: RemarkResolver,
): Promise<RoutingBoard> {
  const partial: string[] = [];
  const groups: RoutingBoard['groups'] = {};
  const sources = await Promise.all(routingFamilies.map(async family => {
    try {
      const payload = await api.get<unknown>(`/config/api-keys/${family}`);
      if (!Array.isArray(payload) || !payload.every(isRecord)) throw new Error('Invalid configuration');
      groups[family] = payload;
      const section = providerSection(family);
      return providerEntries(section, payload).map(({ record, source }) => {
        const weights = source.keyIndex === undefined && Array.isArray(record.keys)
          ? record.keys.filter(isRecord).map(key => weight(key.weight)) : [weight(record.weight)];
        const member: RoutingMember = {
          key: `provider:${family}:${source.groupIndex}:${source.keyIndex ?? 'group'}`,
          name: readString(source.group, 'name') || family, family,
          priority: number(record.priority),
          weights, kind: 'provider', keyCount: weights.length,
          prefix: readString(record, 'prefix'),
          disabled: source.group.disabled === true || record.disabled === true
            || (Array.isArray(record['excluded-models']) && record['excluded-models'].includes('*')),
          unavailable: false, runtimeOnly: false, groupIndex: source.groupIndex, keyIndex: source.keyIndex,
        };
        return { member, section, record, source };
      });
    } catch (error) {
      if (String(error).includes('Management API error (404): not_found')) { groups[family] = []; return []; }
      partial.push(family); return [];
    }
  }));
  const entries = sources.flat();
  const flatProviders = entries.map(entry => entry.member);
  if (entries.length) {
    try {
      const remarks = await resolveEntryRemarks(entries, remarkResolver);
      flatProviders.forEach((member, index) => {
        const remark = remarks[index]?.trim();
        if (remark !== undefined) member.remark = remark;
      });
    } catch {
      // Keep channel names when local settings are unavailable.
    }
  }

  const credentials = await api.get<unknown>('/credentials');
  if (!isRecord(credentials) || !Array.isArray(credentials.files) || !credentials.files.every(isRecord)) throw new Error(message('invalid'));
  const members = [...flatProviders, ...credentials.files.map((file, index): RoutingMember => {
    const name = readString(file, 'name');
    return {
      key: `credential:${name || readString(file, 'auth_index') || index}`, name: name || readString(file, 'provider'),
      credentialName: name, family: readString(file, 'provider', 'type'), priority: number(file.priority), weights: [weight(file.weight)],
      kind: 'credential', keyCount: 1, prefix: readString(file, 'prefix'),
      disabled: file.disabled === true, unavailable: file.unavailable === true,
      runtimeOnly: file.runtime_only === true || !name,
    };
  })];
  let raw: unknown;
  try { raw = await api.get('/config/routing'); }
  catch (error) {
    if (!String(error).includes('Management API error (404): not_found')) throw error;
    raw = {};
  }
  if (!isRecord(raw)) throw new Error(message('invalid'));
  const retry = isRecord(raw.retry) ? raw.retry : {};
  const cooldown = isRecord(raw.cooldown) ? raw.cooldown : {};
  const strategy = raw.strategy;
  const settings: RoutingSettings = {
    strategy: strategy === 'fill-first' || strategy === 'weighted-round-robin' ? strategy : 'round-robin',
    session_affinity: raw['session-affinity'] === true, session_affinity_ttl: readString(raw, 'session-affinity-ttl'),
    request_retry: number(retry['request-retry']), max_retry_credentials: number(retry['max-retry-credentials']),
    max_retry_interval: number(retry['max-retry-interval']), disable_cooling: cooldown['disable-cooling'] === true,
    transient_error_cooldown_seconds: number(cooldown['transient-error-cooldown-seconds']),
  };
  partial.sort();
  const sealed = canonical({ groups, raw, members, partial });
  const revision = await digestSha256Hex(sealed);
  return { revision, members, settings, groups, partial };
}

export function validateRoutingPlan(board: RoutingBoard, plan: RoutingPlan) {
  if (board.partial.length) throw new Error(message('partial'));
  if (board.revision !== plan.revision) throw new Error(message('conflict'));
  if (plan.members.length !== board.members.length || new Set(plan.members.map(member => member.key)).size !== board.members.length) throw new Error(message('invalid'));
  for (const member of plan.members) {
    const original = board.members.find(item => item.key === member.key);
    if (!original || !Number.isSafeInteger(member.priority) || member.priority < -2147483648 || member.priority > 2147483647
      || member.weights.length !== original.weights.length
      || member.weights.some(value => value !== null && (!Number.isSafeInteger(value) || value < 0 || value > 1_000_000))
      || (original.runtimeOnly && (member.priority !== original.priority || canonical(member.weights) !== canonical(original.weights)))) throw new Error(message('invalid'));
  }
  if (!['round-robin', 'weighted-round-robin', 'fill-first'].includes(plan.settings.strategy)
    || typeof plan.settings.session_affinity !== 'boolean' || typeof plan.settings.disable_cooling !== 'boolean'
    || typeof plan.settings.session_affinity_ttl !== 'string'
    || (plan.settings.session_affinity_ttl !== '' && !/^(?:\d+(?:\.\d+)?(?:ns|us|µs|ms|s|m|h))+$/.test(plan.settings.session_affinity_ttl))) throw new Error(message('invalid'));
  for (const key of ['request_retry', 'max_retry_credentials', 'max_retry_interval', 'transient_error_cooldown_seconds'] as const) {
    if (!Number.isSafeInteger(plan.settings[key]) || plan.settings[key] < (key === 'transient_error_cooldown_seconds' ? -1 : 0) || plan.settings[key] > 2147483647) throw new Error(message('invalid'));
  }
}

// Routing edits only change priorities and weights, preserving group and key positions.
export function routingRemarkMoves(section: ProviderSection, before: RoutingBoard['groups'][string], after: RoutingBoard['groups'][string]) {
  const locators = (groups: typeof before) => providerEntries(section, groups)
    .map(({ record }) => apiAccessRemarkLocatorFromRecord(section, record));
  const previous = locators(before);
  const next = locators(after);
  const unique = (records: ApiAccessRemarkLocator[]) => {
    const ids = records.map(record => providerRemarkIdentity(section, record));
    const seen = new Set<string>();
    const duplicates = new Set<string>();
    for (const id of ids) {
      if (seen.has(id)) duplicates.add(id);
      seen.add(id);
    }
    return ids.map(id => duplicates.has(id) ? null : id);
  };
  const from = unique(previous), to = unique(next);
  const moves: [ApiAccessRemarkLocator, ApiAccessRemarkLocator][] = [];
  previous.forEach((record, i) => {
    if (from[i] && to[i] && from[i] !== to[i]) moves.push([record, next[i]]);
  });
  return moves;
}

export async function applyRoutingPlan(plan: RoutingPlan, api: RoutingApi = managementApi): Promise<RoutingBoard> {
  const current = await readRoutingBoard(api);
  validateRoutingPlan(current, plan);
  const groups = structuredClone(current.groups);
  const changedFamilies = new Set<string>();
  const writes: (() => Promise<unknown>)[] = [];
  for (const original of current.members) {
    const edited = plan.members.find(member => member.key === original.key)!;
    if (original.priority === edited.priority && canonical(original.weights) === canonical(edited.weights)) continue;
    if (original.credentialName) {
      const fields: Record<string, ManagementJson> = { name: original.credentialName };
      if (original.priority !== edited.priority) fields.priority = edited.priority;
      if (original.weights[0] !== edited.weights[0]) fields.weight = edited.weights[0];
      writes.push(() => api.patch('/credentials/fields', fields));
    } else {
      const group = groups[original.family][original.groupIndex!];
      const keys = Array.isArray(group.keys) ? group.keys.filter(isRecord) : [];
      const target = original.keyIndex === undefined ? group : keys[original.keyIndex];
      if (original.priority !== edited.priority) target.priority = edited.priority;
      edited.weights.forEach((value, index) => {
        if (value === original.weights[index]) return;
        const key = original.keyIndex === undefined ? keys[index] ?? target : target;
        if (value === null) delete key.weight; else key.weight = value;
      });
      changedFamilies.add(original.family);
    }
  }
  for (const family of changedFamilies) {
    const section = providerSection(family);
    const hasNotes = current.members.some(member => member.kind === 'provider' && member.family === family && member.remark !== undefined);
    const moves = hasNotes ? routingRemarkMoves(section, current.groups[family], groups[family]) : [];
    writes.push(async () => {
      await api.put(`/config/api-keys/${family}`, groups[family].map(cleanProviderGroup) as ManagementJson);
      if (moves.length) await saveApiAccessRemark({ update: { providerSection: section, moves } });
    });
  }
  for (const key of Object.keys(routingSettingPaths) as (keyof RoutingSettings)[]) {
    if (plan.settings[key] !== current.settings[key]) writes.push(() => api.put(`/config/routing/${routingSettingPaths[key]}`, plan.settings[key]));
  }
  try { for (const write of writes) await write(); }
  catch (error) { throw new Error(`${message('writeFailed')} ${String(error)}`); }
  return readRoutingBoard(api);
}
