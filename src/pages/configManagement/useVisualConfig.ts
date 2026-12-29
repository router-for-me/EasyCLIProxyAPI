import { useCallback, useMemo, useReducer } from 'react';
import { isAlias, isMap, isScalar, isSeq, parseDocument } from 'yaml';
import type { Node, Pair, YAMLMap, YAMLSeq } from 'yaml';
import type {
  CodexLiveICEServerDraft,
  DisableImageGenerationMode,
  PayloadFilterRule,
  PayloadParamEntry,
  PayloadParamValidationErrorCode,
  PayloadParamValueType,
  PayloadReplaceRule,
  PayloadRule,
  PluginStoreAuthApplyTo,
  PluginStoreAuthRule,
  PluginStoreAuthType,
  RoutingStrategy,
  VisualConfigValidationErrors,
  VisualConfigValues,
} from './visualConfig';
import { DEFAULT_VISUAL_VALUES, isPayloadReplaceRole } from './visualConfig';
import { assertConfigListsUnchanged, ConfigDraftConflictError } from './configPatch';

type YamlDocument = ReturnType<typeof parseDocument>;
type YamlPath = readonly string[];
type SensitivePatternReplacement = VisualConfigValues['antigravitySensitivePatternsReplace'][number];

const hasOwn = (obj: object, key: string) => Object.prototype.hasOwnProperty.call(obj, key);
const asRecord = (value: unknown): Record<string, unknown> | null =>
  value !== null && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
const cleanList = (values: string[]) => values.map((v) => v.trim()).filter(Boolean);
const parseStringList = (raw: unknown): string[] =>
  Array.isArray(raw) ? raw.map((item) => String(item ?? '').trim()).filter(Boolean) : [];

function readPathFromRecord(root: Record<string, unknown>, path: YamlPath): unknown {
  let cur: unknown = root;
  for (const seg of path) {
    const rec = asRecord(cur);
    if (!rec) return undefined;
    cur = rec[seg];
  }
  return cur;
}

/** Match yaml.v3's typed bool decoder, including its YAML 1.1 string spellings. */
function readConfigBoolean(value: unknown, fallback: boolean): boolean {
  if (typeof value === 'boolean') return value;
  if (typeof value !== 'string') return fallback;
  switch (value) {
    case 'y': case 'Y': case 'yes': case 'Yes': case 'YES': case 'on': case 'On': case 'ON':
      return true;
    case 'n': case 'N': case 'no': case 'No': case 'NO': case 'off': case 'Off': case 'OFF':
      return false;
    default:
      return fallback;
  }
}

function deepClone<T>(value: T): T {
  return typeof structuredClone === 'function' ? structuredClone(value) : (JSON.parse(JSON.stringify(value)) as T);
}

/** O(N) structural equality avoiding JSON.stringify allocations. */
function deepEqual(a: unknown, b: unknown, ignoreId = false): boolean {
  if (Object.is(a, b)) return true;
  if (a === null || b === null || typeof a !== 'object' || typeof b !== 'object') return false;
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i += 1) {
      if (!deepEqual(a[i], b[i], ignoreId)) return false;
    }
    return true;
  }
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  let leftCount = 0;
  for (const k of leftKeys) {
    if (ignoreId && k === 'id') continue;
    const lv = left[k];
    if (lv === undefined && !hasOwn(right, k)) continue;
    leftCount += 1;
    if (!deepEqual(lv, right[k], ignoreId)) return false;
  }
  let rightCount = 0;
  for (const k of rightKeys) {
    if (ignoreId && k === 'id') continue;
    if (right[k] === undefined && !hasOwn(left, k)) continue;
    rightCount += 1;
  }
  return leftCount === rightCount;
}

function equalOptionalArray<T>(a: T[] | undefined, b: T[] | undefined, ignoreId = false): boolean {
  return deepEqual(a ?? [], b ?? [], ignoreId);
}

function arePayloadModelsEqual(left: PayloadRule['models'], right: PayloadRule['models']): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const a = left[i];
    const b = right[i];
    if (
      !a || !b || a.id !== b.id || a.name !== b.name || a.protocol !== b.protocol || a.fromProtocol !== b.fromProtocol ||
      !equalOptionalArray(a.headers, b.headers) ||
      !equalOptionalArray(a.match, b.match) ||
      !equalOptionalArray(a.notMatch, b.notMatch) ||
      !equalOptionalArray(a.exist, b.exist) ||
      !equalOptionalArray(a.notExist, b.notExist)
    ) return false;
  }
  return true;
}

function arePayloadRulesEqual(left: PayloadRule[], right: PayloadRule[]): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  return left.every((a, i) => {
    const b = right[i];
    return Boolean(b && a.id === b.id && arePayloadModelsEqual(a.models, b.models) && deepEqual(a.params, b.params));
  });
}

function arePayloadFilterRulesEqual(left: PayloadFilterRule[], right: PayloadFilterRule[]): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  return left.every((a, i) => {
    const b = right[i];
    return Boolean(b && a.id === b.id && arePayloadModelsEqual(a.models, b.models) && deepEqual(a.params, b.params));
  });
}

// ---------- Declarative field registries ----------

export const ICE_KEY = 'codexLiveMediaRelayICEServers' as const;
const ICE_PATH: YamlPath = ['oauth', 'providers', 'codex', 'live-media-relay', 'ice-servers'];
export const iceURLs = (text: string) => cleanList(text.split('\n'));

const SERVER_FIELDS = [
  ['githubToken', 'server.github-token', 'string'],
  ['trustedProxies', 'server.trusted-proxies', 'list'],
  ['discoveryEnabled', 'server.discovery.enabled', 'boolean'],
  ['discoveryServiceName', 'server.discovery.service-name', 'string'],
  ['discoveryServiceType', 'server.discovery.service-type', 'string'],
  ['discoverySubtypes', 'server.discovery.subtypes', 'list'],
  ['discoveryInterfacesInclude', 'server.discovery.interfaces.include', 'list'],
  ['discoveryInterfacesExclude', 'server.discovery.interfaces.exclude', 'list'],
  ['discoveryAuthRequired', 'server.discovery.auth-required', 'boolean'],
  ['discoveryAdvertiseManagement', 'server.discovery.advertise-management', 'boolean'],
] as const;

const SERVER_SPECS = SERVER_FIELDS.map(([key, path, kind]) => ({ key, path: path.split('.'), kind }));

const ADDITION_FIELDS = [
  ['routingSessionAffinitySubagents', 'routing.session-affinity-subagents', 'boolean'],
  ['saveCooldownStatus', 'routing.cooldown.save-cooldown-status', 'boolean'],
  ['transientErrorCooldownSeconds', 'routing.cooldown.transient-error-cooldown-seconds', 'integer'],
  ['videoResultAuthCacheTTL', 'multimedia.video-result-auth-cache-ttl', 'string'],
  ['claudeHeaderTimezone', 'upstream.claude.header-defaults.timezone', 'string'],
  ['claudeModelLevelCooling', 'upstream.claude.model-level-cooling', 'boolean'],
  ['claudeDisableCloakMode', 'upstream.claude.disable-claude-cloak-mode', 'boolean'],
  ['claudeCodeDisableCloakingModelList', 'upstream.claude.disable-cloaking-model-list', 'boolean'],
  ['codexDisableCloaking', 'upstream.codex.disable-codex-cloaking', 'boolean'],
  ['codexModelLevelCooling', 'upstream.codex.model-level-cooling', 'boolean'],
  ['codexStreamBootstrapBuffering', 'upstream.codex.stream-bootstrap-buffering', 'boolean'],
  ['codexStreamBootstrapTimeout', 'upstream.codex.stream-bootstrap-timeout', 'string'],
  ['codexOptimizeMultiAgentV2', 'client.codex.optimize-multi-agent-v2', 'boolean'],
  ['codexOrphanDelegationCompatibility', 'upstream.codex.orphan-delegation-compatibility', 'boolean'],
  ['codexResponseSteering', 'upstream.codex.response-steering', 'boolean'],
  ['antigravityConnectionPoolEnabled', 'oauth.providers.antigravity.connection-pool.enabled', 'boolean'],
  ['antigravityConnectionPoolIdleTimeout', 'oauth.providers.antigravity.connection-pool.idle-conn-timeout', 'string'],
  ['antigravityConnectionPoolMaxIdleConnsPerHost', 'oauth.providers.antigravity.connection-pool.max-idle-conns-per-host', 'integer'],
  ['xaiInjectXSearch', 'upstream.xai.inject-x-search', 'boolean'],
  ['codexLiveMediaRelayEnabled', 'oauth.providers.codex.live-media-relay.enabled', 'boolean'],
  ['codexLiveMediaRelayMaxSessions', 'oauth.providers.codex.live-media-relay.max-sessions', 'integer'],
  ['codexLiveMediaRelayDisablePrivateRemoteIPs', 'oauth.providers.codex.live-media-relay.disable-private-remote-ips', 'boolean'],
  ['codexLiveMediaRelayPublicIP', 'oauth.providers.codex.live-media-relay.public-ip', 'string'],
  ['codexLiveMediaRelayUDPPortMin', 'oauth.providers.codex.live-media-relay.udp-port-min', 'integer'],
  ['codexLiveMediaRelayUDPPortMax', 'oauth.providers.codex.live-media-relay.udp-port-max', 'integer'],
] as const;

const ADDITION_SPECS = ADDITION_FIELDS.map(([key, path, kind]) => ({ key, path: path.split('.'), kind }));

type CoreFieldKind = 'string' | 'int' | 'bool';
type CoreFieldSpec = {
  key: keyof VisualConfigValues;
  path: readonly string[];
  kind: CoreFieldKind;
  defaultBool?: boolean;
};

const STANDALONE_CORE_FIELDS: readonly CoreFieldSpec[] = [
  { key: 'host', path: ['server', 'host'], kind: 'string' },
  { key: 'port', path: ['server', 'port'], kind: 'int' },
  { key: 'authDir', path: ['oauth', 'auth-dir'], kind: 'string' },
  { key: 'debug', path: ['observability', 'logs', 'debug'], kind: 'bool' },
  { key: 'commercialMode', path: ['server', 'commercial-mode'], kind: 'bool' },
  { key: 'loggingToFile', path: ['observability', 'logs', 'logging-to-file'], kind: 'bool' },
  { key: 'logsMaxTotalSizeMb', path: ['observability', 'logs', 'logs-max-total-size-mb'], kind: 'int' },
  { key: 'errorLogsMaxFiles', path: ['observability', 'logs', 'error-logs-max-files'], kind: 'int' },
  { key: 'usageStatisticsEnabled', path: ['observability', 'usage', 'usage-statistics-enabled'], kind: 'bool' },
  { key: 'redisUsageQueueRetentionSeconds', path: ['observability', 'usage', 'redis-usage-queue-retention-seconds'], kind: 'int' },
  { key: 'proxyUrl', path: ['requests', 'proxy-url'], kind: 'string' },
  { key: 'forceModelPrefix', path: ['routing', 'force-model-prefix'], kind: 'bool' },
  { key: 'passthroughHeaders', path: ['requests', 'passthrough-headers'], kind: 'bool' },
  { key: 'requestRetry', path: ['routing', 'retry', 'request-retry'], kind: 'int' },
  { key: 'maxRetryCredentials', path: ['routing', 'retry', 'max-retry-credentials'], kind: 'int' },
  { key: 'maxRetryInterval', path: ['routing', 'retry', 'max-retry-interval'], kind: 'int' },
  { key: 'disableCooling', path: ['routing', 'cooldown', 'disable-cooling'], kind: 'bool' },
  { key: 'gptImage2BaseModel', path: ['multimedia', 'gpt-image-2-base-model'], kind: 'string' },
  { key: 'authAutoRefreshWorkers', path: ['oauth', 'auth-auto-refresh-workers'], kind: 'int' },
  { key: 'wsAuth', path: ['oauth', 'providers', 'aistudio', 'ws-auth'], kind: 'bool', defaultBool: DEFAULT_VISUAL_VALUES.wsAuth },
  { key: 'antigravitySignatureBypassStrict', path: ['oauth', 'providers', 'antigravity', 'signature-bypass-strict'], kind: 'bool' },
];

type GroupedFieldSpec = { parent: readonly string[]; fields: readonly { key: keyof VisualConfigValues; leaf: string; kind: CoreFieldKind }[] };

const GROUPED_CORE_FIELDS: readonly GroupedFieldSpec[] = [
  {
    parent: ['server', 'tls'],
    fields: [
      { key: 'tlsEnable', leaf: 'enable', kind: 'bool' },
      { key: 'tlsCert', leaf: 'cert', kind: 'string' },
      { key: 'tlsKey', leaf: 'key', kind: 'string' },
    ],
  },
  {
    parent: ['upstream', 'claude', 'header-defaults'],
    fields: [
      { key: 'claudeHeaderUserAgent', leaf: 'user-agent', kind: 'string' },
      { key: 'claudeHeaderPackageVersion', leaf: 'package-version', kind: 'string' },
      { key: 'claudeHeaderRuntimeVersion', leaf: 'runtime-version', kind: 'string' },
      { key: 'claudeHeaderOs', leaf: 'os', kind: 'string' },
      { key: 'claudeHeaderArch', leaf: 'arch', kind: 'string' },
      { key: 'claudeHeaderTimeout', leaf: 'timeout', kind: 'string' },
      { key: 'claudeHeaderStabilizeDeviceProfile', leaf: 'stabilize-device-profile', kind: 'bool' },
    ],
  },
  {
    parent: ['oauth', 'providers', 'codex', 'header-defaults'],
    fields: [
      { key: 'codexHeaderUserAgent', leaf: 'user-agent', kind: 'string' },
      { key: 'codexHeaderBetaFeatures', leaf: 'beta-features', kind: 'string' },
    ],
  },
];

const MGMT_FIELDS: readonly { key: keyof VisualConfigValues; leaf: string; kind: CoreFieldKind }[] = [
  { key: 'rmAllowRemote', leaf: 'allow-remote', kind: 'bool' },
  { key: 'rmSecretKey', leaf: 'secret-key', kind: 'string' },
  { key: 'rmDisableControlPanel', leaf: 'disable-control-panel', kind: 'bool' },
  { key: 'rmDisableAutoUpdatePanel', leaf: 'disable-auto-update-panel', kind: 'bool' },
  { key: 'rmPanelRepo', leaf: 'panel-github-repository', kind: 'string' },
];

const ROUTING_FIELDS_SET = [
  'forceModelPrefix', 'requestRetry', 'maxRetryCredentials', 'maxRetryInterval',
  'disableCooling', 'routingStrategy', 'routingSessionAffinity', 'routingSessionAffinityTTL',
] as const;

const SCALAR_DIRTY_KEYS: readonly (keyof VisualConfigValues)[] = [
  ...ADDITION_SPECS.map((s) => s.key),
  ...STANDALONE_CORE_FIELDS.map((s) => s.key),
  ...GROUPED_CORE_FIELDS.flatMap((g) => g.fields.map((f) => f.key)),
  ...MGMT_FIELDS.map((f) => f.key),
  'pluginsEnabled', 'disableImageGeneration', 'antigravitySignatureCacheEnabled',
  'quotaAntigravityCredits', 'routingStrategy', 'routingSessionAffinity',
  'routingSessionAffinityTTL', 'apiKeysText',
];

const SENSITIVE_REPLACEMENT_FIELDS = [
  ['antigravitySensitiveWordsReplace', 'antigravity', 'sensitive-words-replace'],
  ['devinSensitiveWordsReplace', 'devin', 'sensitive-words-replace'],
  ['antigravitySensitivePatternsReplace', 'antigravity', 'sensitive-patterns-replace'],
  ['devinSensitivePatternsReplace', 'devin', 'sensitive-patterns-replace'],
] as const;

const PAYLOAD_DIRTY_FIELDS = [
  'payloadDefaultRules', 'payloadDefaultRawRules', 'payloadOverrideRules',
  'payloadOverrideRawRules', 'payloadFilterRules', 'payloadReplaceRules',
] as const;
const PAYLOAD_SECTIONS = ['default', 'default-raw', 'override', 'override-raw', 'filter', 'replace'] as const;
const hasPayloadDirtyFields = (dirty: ReadonlySet<string>) => PAYLOAD_DIRTY_FIELDS.some((f) => dirty.has(f));

const PLUGIN_STORE_AUTH_TYPES: PluginStoreAuthType[] = ['none', 'bearer', 'basic', 'header', 'github-token'];
const PLUGIN_STORE_AUTH_APPLY_TO: PluginStoreAuthApplyTo[] = ['registry', 'metadata', 'artifact'];

// ---------- YAML AST helpers ----------

const docHas = (doc: YamlDocument, path: YamlPath) => doc.hasIn(path);

function preserveNodeComments(previous: Node | null | undefined, next: Node): Node {
  if (!previous) return next;
  next.comment = previous.comment;
  next.commentBefore = previous.commentBefore;
  next.spaceBefore = previous.spaceBefore;
  return next;
}

function ensureParents(doc: YamlDocument, path: YamlPath): void {
  for (let i = 1; i < path.length; i += 1) {
    const parent = path.slice(0, i);
    const old = doc.getIn(parent, true);
    if (!isMap(old)) {
      const replacement = doc.createNode({});
      if (isScalar(old) || isSeq(old)) preserveNodeComments(old, replacement);
      doc.setIn(parent, replacement);
    }
  }
}

function ensureMapInDoc(doc: YamlDocument, path: YamlPath): void {
  if (!isMap(doc.getIn(path, true))) doc.setIn(path, doc.createNode({}));
}

function deleteIfMapEmpty(doc: YamlDocument, path: YamlPath): void {
  const value = doc.getIn(path, true);
  if (isMap(value) && value.items.length === 0) deletePathInDoc(doc, path);
}

/** Prune only ancestors made empty by this deletion; keep unknown sibling nodes. */
function deletePathInDoc(doc: YamlDocument, path: YamlPath): void {
  doc.deleteIn(path);
  if (path.length > 1) deleteIfMapEmpty(doc, path.slice(0, -1));
}

function setStringInDoc(doc: YamlDocument, path: YamlPath, value: unknown): void {
  const safe = typeof value === 'string' ? value : '';
  if (safe.trim() !== '') doc.setIn(path, safe);
  else if (docHas(doc, path)) doc.setIn(path, '');
}

function setStringListInDoc(doc: YamlDocument, path: YamlPath, values: string[]): void {
  const nextValues = cleanList(values);
  if (nextValues.length > 0) doc.setIn(path, nextValues);
  else if (docHas(doc, path)) deletePathInDoc(doc, path);
}

function setIntFromStringInDoc(doc: YamlDocument, path: YamlPath, value: unknown): void {
  const trimmed = (typeof value === 'string' ? value : '').trim();
  if (trimmed === '') {
    if (docHas(doc, path)) deletePathInDoc(doc, path);
    return;
  }
  if (!/^-?\d+$/.test(trimmed)) return;
  const parsed = Number(trimmed);
  if (Number.isSafeInteger(parsed)) doc.setIn(path, parsed);
}

function writeCoreField(doc: YamlDocument, path: YamlPath, kind: CoreFieldKind, value: unknown): void {
  if (kind === 'bool') doc.setIn(path, Boolean(value));
  else if (kind === 'int') setIntFromStringInDoc(doc, path, value);
  else setStringInDoc(doc, path, value);
}

function readCoreField(raw: unknown, kind: CoreFieldKind, defaultBool = false): string | boolean {
  if (kind === 'bool') return Boolean(raw ?? defaultBool);
  if (kind === 'int') return String(raw ?? '');
  return typeof raw === 'string' ? raw : '';
}

function setDisableImageGenerationInDoc(doc: YamlDocument, path: YamlPath, value: DisableImageGenerationMode): void {
  if (value === 'chat' || value === 'passthrough') doc.setIn(path, value);
  else if (value === 'true') doc.setIn(path, true);
  else if (docHas(doc, path)) doc.setIn(path, false);
}

const mapPair = (map: YAMLMap, key: string): Pair | undefined =>
  map.items.find((pair) => String(isScalar(pair.key) ? pair.key.value : pair.key) === key);

function updatePairValue(doc: YamlDocument, pair: Pair, value: unknown): void {
  if (isScalar(pair.value) && (value === null || typeof value !== 'object')) {
    pair.value.value = value;
    return;
  }
  const previous = pair.value && typeof pair.value === 'object' ? (pair.value as Node) : undefined;
  pair.value = preserveNodeComments(previous, doc.createNode(value));
}

function setMapValue(doc: YamlDocument, map: YAMLMap, key: string, value: unknown): void {
  const pair = mapPair(map, key);
  if (pair) updatePairValue(doc, pair, value);
  else map.items.push(doc.createPair(key, value));
}

function deleteMapValue(map: YAMLMap, key: string): void {
  const pair = mapPair(map, key);
  if (pair) map.items.splice(map.items.indexOf(pair), 1);
}

function ensureCollectionValue<T extends YAMLMap | YAMLSeq>(
  doc: YamlDocument,
  map: YAMLMap,
  key: string,
  guard: (node: unknown) => node is T,
  empty: Record<string, never> | never[],
): T {
  const pair = mapPair(map, key);
  if (pair && guard(pair.value)) return pair.value;
  const next = doc.createNode(empty);
  if (!guard(next)) throw new Error('Expected YAML collection');
  if (pair) {
    pair.value = preserveNodeComments(
      pair.value && typeof pair.value === 'object' ? (pair.value as Node) : undefined,
      next,
    );
  } else {
    map.items.push(doc.createPair(key, next));
  }
  return next;
}

const ensureMapValue = (doc: YamlDocument, map: YAMLMap, key: string) =>
  ensureCollectionValue(doc, map, key, isMap, {});
const ensureSeqValue = (doc: YamlDocument, map: YAMLMap, key: string) =>
  ensureCollectionValue(doc, map, key, isSeq, []);

function replaceSequenceItems(seq: YAMLSeq, items: Node[]): void {
  const comments = new Map<Node, string | null | undefined>();
  (seq.items as Node[]).forEach((item, index) => {
    comments.set(item, index === 0 ? seq.commentBefore : item.commentBefore);
  });
  items.forEach((item) => { item.commentBefore = comments.get(item); });
  seq.items = items;
  seq.commentBefore = items.length > 0 ? items[0].commentBefore : undefined;
  if (items[0]) items[0].commentBefore = undefined;
}

function replaceMapItems(map: YAMLMap, items: Pair[]): void {
  const comments = new Map<Pair, string | null | undefined>();
  map.items.forEach((pair, index) => {
    const key = pair.key && typeof pair.key === 'object' ? (pair.key as Node) : undefined;
    comments.set(pair, index === 0 ? map.commentBefore : key?.commentBefore);
  });
  items.forEach((pair) => {
    const key = pair.key && typeof pair.key === 'object' ? (pair.key as Node) : undefined;
    if (key) key.commentBefore = comments.get(pair);
  });
  map.items = items;
  const firstKey = items[0]?.key;
  const firstKeyNode = firstKey && typeof firstKey === 'object' ? (firstKey as Node) : undefined;
  map.commentBefore = firstKeyNode?.commentBefore;
  if (firstKeyNode) firstKeyNode.commentBefore = undefined;
}

/** O(N) sequence sync preserving existing YAML scalar/alias nodes and comments. */
function syncStringSequence(
  doc: YamlDocument,
  map: YAMLMap,
  key: string,
  baseline: string[] | undefined,
  desired: string[] | undefined,
  normalize = (value: string) => value.trim(),
): void {
  const values = (desired ?? []).map(normalize).filter(Boolean);
  if (values.length === 0) {
    deleteMapValue(map, key);
    return;
  }
  const seq = ensureSeqValue(doc, map, key);
  const buckets = new Map<string, number[]>();
  (baseline ?? []).forEach((raw, index) => {
    const k = normalize(raw);
    const list = buckets.get(k);
    if (list) list.push(index);
    else buckets.set(k, [index]);
  });
  const items = values.map((value) => {
    const matchIndex = buckets.get(value)?.shift();
    const existing = matchIndex !== undefined ? seq.items[matchIndex] : undefined;
    if (isScalar(existing)) {
      existing.value = value;
      return existing;
    }
    if (isAlias(existing)) return existing;
    return doc.createNode(value);
  });
  replaceSequenceItems(seq, items);
}

function syncEntryMap<T extends { id: string }>(
  doc: YamlDocument,
  map: YAMLMap,
  baseline: T[],
  desired: T[],
  getKey: (entry: T) => string,
  getValue: (entry: T) => unknown,
): void {
  const pairsById = new Map<string, Pair>();
  const managedKeys = new Set<string>();
  for (const entry of baseline) {
    const k = getKey(entry);
    managedKeys.add(k);
    const pair = mapPair(map, k);
    if (pair) pairsById.set(entry.id, pair);
  }
  const entries = desired.filter((entry) => getKey(entry).trim());
  const desiredKeys = new Set(entries.map((entry) => getKey(entry).trim()));
  const items = entries.map((entry) => {
    const key = getKey(entry).trim();
    const pair = pairsById.get(entry.id) ?? doc.createPair(key, getValue(entry));
    if (isScalar(pair.key)) pair.key.value = key;
    else pair.key = doc.createNode(key);
    updatePairValue(doc, pair, getValue(entry));
    return pair;
  });
  const unmanagedItems = map.items.filter((pair) => {
    const key = String(isScalar(pair.key) ? pair.key.value : pair.key);
    return !managedKeys.has(key) && !desiredKeys.has(key);
  });
  replaceMapItems(map, [...items, ...unmanagedItems]);
}

// ---------- Validation ----------

const getIntegerError = (value: string): 'integer' | undefined => {
  const t = value.trim();
  return !t || (/^-?\d+$/.test(t) && Number.isSafeInteger(Number(t))) ? undefined : 'integer';
};
const getNonNegativeIntegerError = (value: string): 'non_negative_integer' | undefined =>
  !value.trim() || (!getIntegerError(value) && Number(value.trim()) >= 0) ? undefined : 'non_negative_integer';
const getIntRangeError = <E extends string>(value: string, min: number, max: number, code: E): E | undefined => {
  const t = value.trim();
  if (!t) return undefined;
  const n = Number(t);
  return /^\d+$/.test(t) && n >= min && n <= max ? undefined : code;
};

/** Go time.ParseDuration grammar (not JS dates); bounds are signed int64 nanoseconds. */
function goDurationSeconds(input: string): number | undefined {
  if (/^[+-]?0$/.test(input)) return 0;
  if (!/^[+-]?(?:(?:\d+(?:\.\d*)?|\.\d+)(?:ns|us|µs|μs|ms|s|m|h))+$/.test(input)) return undefined;
  const units: Record<string, bigint> = {
    ns: 1n, us: 1000n, µs: 1000n, μs: 1000n, ms: 1000000n, s: 1000000000n, m: 60000000000n, h: 3600000000000n,
  };
  let nanos = 0n;
  for (const match of input.matchAll(/(\d+(?:\.\d*)?|\.\d+)(ns|us|µs|μs|ms|s|m|h)/g)) {
    const [whole, fraction = ''] = match[1].split('.');
    const unit = units[match[2]];
    nanos += BigInt(whole || '0') * unit;
    if (fraction) nanos += (BigInt(fraction) * unit) / 10n ** BigInt(fraction.length);
  }
  const negative = input.startsWith('-');
  if (nanos > (negative ? 9223372036854775808n : 9223372036854775807n)) return undefined;
  return Number(negative ? -nanos : nanos) / 1e9;
}

const validIPv4 = (raw: string): boolean =>
  /^(?:0|[1-9]\d{0,2})(?:\.(?:0|[1-9]\d{0,2})){3}$/.test(raw) && raw.split('.').every((p) => Number(p) <= 255);

function validIPv6(raw: string): boolean {
  if (!raw.includes(':') || !/^[\da-fA-F:.]+$/.test(raw)) return false;
  if (raw.includes('.') && !validIPv4(raw.slice(raw.lastIndexOf(':') + 1))) return false;
  try {
    return new URL(`http://[${raw}]/`).hostname.startsWith('[');
  } catch {
    return false;
  }
}

const validIP = (raw: string) => (raw.includes(':') ? validIPv6(raw) : validIPv4(raw));

function validTrustedProxy(raw: string): boolean {
  const parts = raw.trim().split('/');
  if (parts.length > 2) return false;
  const [ip, prefix] = parts;
  const ipv6 = ip.includes(':');
  if (!(ipv6 ? validIPv6(ip) : validIPv4(ip))) return false;
  return prefix === undefined || (/^\d+$/.test(prefix) && Number(prefix) <= (ipv6 ? 128 : 32));
}

export function getVisualConfigValidationErrors(
  values: VisualConfigValues,
  dirtyFields?: ReadonlySet<string>,
  requireRetention = false,
): VisualConfigValidationErrors {
  const serviceType = values.discoveryServiceType.trim();
  const errors: VisualConfigValidationErrors = {
    trustedProxies: cleanList(values.trustedProxies).every(validTrustedProxy) ? undefined : 'invalid_trusted_proxies',
    discoveryServiceType:
      !values.discoveryEnabled || !serviceType || /^_[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,13}[a-zA-Z0-9])?\._tcp$/.test(serviceType)
        ? undefined
        : 'invalid_discovery_service_type',
    port: getIntRangeError(values.port, 1, 65535, 'port_range'),
    errorLogsMaxFiles: getNonNegativeIntegerError(values.errorLogsMaxFiles),
    logsMaxTotalSizeMb: getNonNegativeIntegerError(values.logsMaxTotalSizeMb),
    redisUsageQueueRetentionSeconds: requireRetention && !values.redisUsageQueueRetentionSeconds.trim()
      ? 'integer_range_1_3600'
      : getIntRangeError(values.redisUsageQueueRetentionSeconds, 1, 3600, 'integer_range_1_3600'),
    requestRetry: getNonNegativeIntegerError(values.requestRetry),
    maxRetryCredentials: getIntegerError(values.maxRetryCredentials),
    maxRetryInterval: getIntegerError(values.maxRetryInterval),
    authAutoRefreshWorkers: getIntegerError(values.authAutoRefreshWorkers),
    'streaming.keepaliveSeconds': getIntegerError(values.streaming.keepaliveSeconds),
    'streaming.bootstrapRetries': getIntegerError(values.streaming.bootstrapRetries),
    'streaming.nonstreamKeepaliveInterval': getIntegerError(values.streaming.nonstreamKeepaliveInterval),
  };

  for (const { key, kind } of ADDITION_SPECS) {
    if (kind !== 'integer') continue;
    const value = String(values[key]).trim();
    if (!value) continue;
    const signed =
      key === 'transientErrorCooldownSeconds' ||
      key === 'antigravityConnectionPoolMaxIdleConnsPerHost' ||
      (key === 'codexLiveMediaRelayMaxSessions' && !values.codexLiveMediaRelayEnabled);
    if (getIntegerError(value) || (!signed && Number(value) < 0)) {
      Object.assign(errors, { [key]: signed ? 'integer' : 'non_negative_integer' });
    }
  }

  for (const key of ['videoResultAuthCacheTTL', 'antigravityConnectionPoolIdleTimeout', 'codexStreamBootstrapTimeout'] as const) {
    if (dirtyFields && !dirtyFields.has(key)) continue;
    const value = values[key].trim();
    if (!value) continue;
    const codex = key === 'codexStreamBootstrapTimeout';
    if (codex && /^(none|unlimited|disabled|off|never)$/i.test(value)) continue;
    const duration = codex && /^\+?\d+$/.test(value) && Number(value) <= 9223372036 ? Number(value) : goDurationSeconds(value);
    if (duration === undefined || (codex && duration < 0)) errors[key] = 'invalid_duration';
    else if (key === 'videoResultAuthCacheTTL' && duration <= 0) errors[key] = 'positive_duration';
  }

  const timezone = values.claudeHeaderTimezone.trim();
  if (timezone && timezone !== 'Local') {
    try {
      if (/^[+-]/.test(timezone)) throw new Error('Not an IANA timezone');
      new Intl.DateTimeFormat('en', { timeZone: timezone });
    } catch {
      errors.claudeHeaderTimezone = 'invalid_timezone';
    }
  }

  for (const key of ['codexLiveMediaRelayUDPPortMin', 'codexLiveMediaRelayUDPPortMax'] as const) {
    const err = getIntRangeError(values[key], 0, 65535, 'integer_range_0_65535');
    if (err) errors[key] = err;
  }

  if (values.codexLiveMediaRelayEnabled) {
    const ip = values.codexLiveMediaRelayPublicIP.trim();
    if (ip && !validIP(ip)) errors.codexLiveMediaRelayPublicIP = 'invalid_ip';
    const min = Number(values.codexLiveMediaRelayUDPPortMin.trim());
    const max = Number(values.codexLiveMediaRelayUDPPortMax.trim());
    if (!errors.codexLiveMediaRelayUDPPortMin && !errors.codexLiveMediaRelayUDPPortMax) {
      if ((min === 0) !== (max === 0) || min > max) {
        errors.codexLiveMediaRelayUDPPortMin = errors.codexLiveMediaRelayUDPPortMax = 'udp_port_pair';
      } else if (min && !errors.codexLiveMediaRelayMaxSessions && max - min + 1 < (Number(values.codexLiveMediaRelayMaxSessions) || 32) * 2) {
        errors.codexLiveMediaRelayUDPPortMin = errors.codexLiveMediaRelayUDPPortMax = 'udp_port_capacity';
      }
    }
    const hasInvalidIce = values[ICE_KEY].some((row) => {
      const urls = iceURLs(row.urlsText);
      return !urls.length || urls.some((url) => {
        if (!/^(stun|stuns|turn|turns):/i.test(url) || /\s|%(?![\da-f]{2})/i.test(url)) return true;
        try { new URL(url); return false; } catch { return true; }
      });
    });
    if (hasInvalidIce) errors[ICE_KEY] = 'invalid_ice_servers';
  }
  return errors;
}

export function getPayloadParamValidationError(param: PayloadParamEntry): PayloadParamValidationErrorCode | undefined {
  const trimmedValue = param.value.trim();
  switch (param.valueType) {
    case 'number':
      return trimmedValue && Number.isFinite(Number(trimmedValue)) ? undefined : 'payload_invalid_number';
    case 'boolean': {
      const normalized = trimmedValue.toLowerCase();
      return normalized === 'true' || normalized === 'false' ? undefined : 'payload_invalid_boolean';
    }
    case 'json':
      if (!trimmedValue) return 'payload_invalid_json';
      try { JSON.parse(param.value); return undefined; } catch { return 'payload_invalid_json'; }
    default:
      return undefined;
  }
}

export function hasPayloadParamValidationErrors(rules: PayloadRule[]): boolean {
  return rules.some(
    (rule) =>
      rule.params.some((p) => Boolean(getPayloadParamValidationError(p))) ||
      rule.models.some((m) =>
        (m.match ?? []).some((p) => Boolean(getPayloadParamValidationError(p))) ||
        (m.notMatch ?? []).some((p) => Boolean(getPayloadParamValidationError(p))),
      ),
  );
}

/** Returns translation leaf codes. Literal operands are deliberately never trimmed. */
export function getPayloadReplaceValidationError(rule: PayloadReplaceRule): string | undefined {
  const { role, all, paths } = rule.target;
  const positions = rule.target.positions.trim();
  if (paths !== undefined) {
    if (role || all || positions || !paths.length || paths.some((p) => !p.trim())) return 'payload_replace_invalid_paths';
  } else {
    if (!isPayloadReplaceRole(role)) return 'payload_replace_invalid_target';
    if (
      all
        ? Boolean(positions)
        : positions.split(',').some((pos) => !/^\d+$/.test(pos.trim()) || !Number.isSafeInteger(Number(pos)) || Number(pos) < 1)
    ) return 'payload_replace_invalid_positions';
  }
  if (
    !rule.models.length ||
    rule.models.some((m) =>
      !m.name.trim() || [...(m.match ?? []), ...(m.notMatch ?? [])].some((e) => !e.path.trim() || Boolean(getPayloadParamValidationError(e))),
    )
  ) return 'payload_replace_invalid_models';
  if (rule.invalid || !rule.replacements.length || rule.replacements.some((e) => !e.regex && !e.from)) {
    return 'payload_replace_invalid_replacements';
  }
  return undefined;
}

// ---------- Parsing ----------

export function parseRoutingStrategy(raw: unknown): RoutingStrategy {
  const normalized = String(raw ?? '').trim().toLowerCase();
  if (normalized === 'weighted-round-robin' || normalized === 'weightedroundrobin' || normalized === 'wrr') return 'weighted-round-robin';
  if (normalized === 'fill-first' || normalized === 'fillfirst' || normalized === 'ff') return 'fill-first';
  return 'round-robin';
}

export function parseDisableImageGenerationMode(raw: unknown): DisableImageGenerationMode {
  if (raw === true) return 'true';
  if (typeof raw === 'string') {
    const n = raw.trim().toLowerCase();
    if (n === 'true' || n === 'chat' || n === 'passthrough') return n;
  }
  return 'false';
}

const parseSensitiveWordsReplace = (raw: unknown): Record<string, string> =>
  Object.fromEntries(Object.entries(asRecord(raw) ?? {}).filter((e): e is [string, string] => typeof e[1] === 'string'));

const parseSensitivePatternsReplace = (raw: unknown): SensitivePatternReplacement[] =>
  Array.isArray(raw)
    ? raw.flatMap((item) => {
        const r = asRecord(item);
        return typeof r?.pattern === 'string' && (r.replacement === undefined || typeof r.replacement === 'string') ? [{ pattern: r.pattern, replacement: r.replacement ?? '' }] : [];
      })
    : [];

const parseApiKeysText = (raw: unknown): string =>
  Array.isArray(raw) ? raw.map((v) => (typeof v === 'string' ? v.trim() : '')).filter(Boolean).join('\n') : '';

function parsePayloadParamValue(raw: unknown): { valueType: PayloadParamValueType; value: string } {
  if (typeof raw === 'number') return { valueType: 'number', value: String(raw) };
  if (typeof raw === 'boolean') return { valueType: 'boolean', value: String(raw) };
  if (raw === null || typeof raw === 'object') {
    try { return { valueType: 'json', value: JSON.stringify(raw, null, 2) ?? 'null' }; }
    catch { return { valueType: 'json', value: String(raw) }; }
  }
  return { valueType: 'string', value: String(raw ?? '') };
}

function parseRawPayloadParamValue(raw: unknown): string {
  if (typeof raw === 'string') return raw;
  try { return JSON.stringify(raw, null, 2) ?? ''; } catch { return String(raw ?? ''); }
}

const parsePayloadProtocol = (raw: unknown): string | undefined =>
  typeof raw === 'string' && raw.trim() ? raw : undefined;

function parsePayloadConditions(raw: unknown, idPrefix: string): PayloadParamEntry[] {
  if (!Array.isArray(raw)) return [];
  const entries: PayloadParamEntry[] = [];
  raw.forEach((item, itemIndex) => {
    const record = asRecord(item);
    if (!record) {
      if (typeof item === 'string') entries.push({ id: `${idPrefix}-condition-${itemIndex}-0`, path: item, valueType: 'string', value: '' });
      return;
    }
    Object.entries(record).forEach(([path, value], valueIndex) => {
      const parsed = parsePayloadParamValue(value);
      entries.push({ id: `${idPrefix}-condition-${itemIndex}-${valueIndex}`, path, valueType: parsed.valueType, value: parsed.value });
    });
  });
  return entries;
}

function parsePayloadModelEntries(raw: unknown, idPrefix: string): PayloadRule['models'] {
  if (!Array.isArray(raw)) return [];
  return raw.map((model, index) => {
    const rec = asRecord(model);
    const nameRaw = typeof model === 'string' ? model : (rec?.name ?? rec?.id ?? '');
    const modelId = `${idPrefix}-${index}`;
    const headersRec = asRecord(rec?.headers);
    return {
      id: modelId,
      name: typeof nameRaw === 'string' ? nameRaw : String(nameRaw ?? ''),
      protocol: parsePayloadProtocol(rec?.protocol),
      fromProtocol: parsePayloadProtocol(rec?.['from-protocol']),
      headers: headersRec
        ? Object.entries(headersRec).map(([name, value], i) => ({ id: `${modelId}-header-${i}`, name, value: String(value ?? '') }))
        : [],
      match: parsePayloadConditions(rec?.match, `${modelId}-match`),
      notMatch: parsePayloadConditions(rec?.['not-match'], `${modelId}-not-match`),
      exist: parseStringList(rec?.exist),
      notExist: parseStringList(rec?.['not-exist']),
    };
  });
}

function parsePluginStoreAuthRules(raw: unknown): PluginStoreAuthRule[] {
  if (!Array.isArray(raw)) return [];
  const str = (v: unknown) => (typeof v === 'string' ? v : '');
  return raw
    .map((item, index): PluginStoreAuthRule | null => {
      const r = asRecord(item);
      if (!r) return null;
      const typeRaw = String(r.type ?? '').trim().toLowerCase();
      const rule: PluginStoreAuthRule = {
        id: `plugin-store-auth-${index}`,
        match: str(r.match),
        applyTo: parseStringList(r['apply-to'] ?? r.apply_to)
          .map((s) => s.toLowerCase())
          .filter((s): s is PluginStoreAuthApplyTo => PLUGIN_STORE_AUTH_APPLY_TO.includes(s as PluginStoreAuthApplyTo)),
        type: PLUGIN_STORE_AUTH_TYPES.includes(typeRaw as PluginStoreAuthType) ? (typeRaw as PluginStoreAuthType) : 'none',
        tokenEnv: str(r['token-env']),
        usernameEnv: str(r['username-env']),
        passwordEnv: str(r['password-env']),
        headerName: str(r['header-name']),
        headerValueEnv: str(r['header-value-env']),
        allowInsecure: Boolean(r['allow-insecure'] ?? r.allow_insecure),
      };
      return rule.match.trim() || rule.type !== 'none' || rule.applyTo.length > 0 || rule.tokenEnv.trim() ||
        rule.usernameEnv.trim() || rule.passwordEnv.trim() || rule.headerName.trim() || rule.headerValueEnv.trim() || rule.allowInsecure
        ? rule
        : null;
    })
    .filter((r): r is PluginStoreAuthRule => Boolean(r));
}

function parsePayloadRules(rules: unknown, rawMode = false): PayloadRule[] {
  if (!Array.isArray(rules)) return [];
  const prefix = rawMode ? 'raw-' : '';
  return rules.map((rule, index) => {
    const rec = asRecord(rule) ?? {};
    const paramsRec = asRecord(rec.params);
    return {
      id: rawMode ? `payload-raw-rule-${index}` : `payload-rule-${index}`,
      models: parsePayloadModelEntries(rec.models, `${prefix}model-${index}`),
      params: paramsRec
        ? Object.entries(paramsRec).map(([path, value], pIndex) => {
            if (rawMode) return { id: `raw-param-${index}-${pIndex}`, path, valueType: 'json' as const, value: parseRawPayloadParamValue(value) };
            const parsed = parsePayloadParamValue(value);
            return { id: `param-${index}-${pIndex}`, path, valueType: parsed.valueType, value: parsed.value };
          })
        : [],
    };
  });
}

function parsePayloadFilterRules(rules: unknown): PayloadFilterRule[] {
  if (!Array.isArray(rules)) return [];
  return rules.map((rule, index) => {
    const rec = asRecord(rule) ?? {};
    return {
      id: `payload-filter-rule-${index}`,
      models: parsePayloadModelEntries(rec.models, `filter-model-${index}`),
      params: Array.isArray(rec.params) ? rec.params.map(String) : [],
    };
  });
}

function parsePayloadReplaceRules(raw: unknown, document: YamlDocument): PayloadReplaceRule[] {
  if (raw === undefined) return [];
  const resolve = (node: unknown): unknown => (isAlias(node) ? node.resolve(document) : node);
  const get = (node: unknown, key: string): unknown => {
    const map = resolve(node);
    return isMap(map) ? resolve(map.get(key, true)) : undefined;
  };
  const rules = get(get(get(document.contents, 'requests'), 'payload'), 'replace');
  const isStringOperand = (node: unknown) =>
    isScalar(node) && typeof node.value === 'string' && (!node.tag || node.tag === 'tag:yaml.org,2002:str');
  const isIntegerPosition = (node: unknown) => {
    const scalar = resolve(node);
    if (!isScalar(scalar)) return false;
    if (scalar.tag) return scalar.tag === 'tag:yaml.org,2002:int';
    return document.schema.tags.some((tag) => tag.tag === 'tag:yaml.org,2002:int' && 'test' in tag && tag.test?.test(scalar.source ?? ''));
  };

  return (Array.isArray(raw) ? raw : [raw]).map((item, index) => {
    const record = asRecord(item);
    const target = asRecord(record?.target);
    let invalid = !Array.isArray(raw) || !record || !target;
    if (target?.all !== undefined && typeof target.all !== 'boolean') invalid = true;
    if (
      target?.positions !== undefined &&
      (!Array.isArray(target.positions) || target.positions.some((v) => typeof v !== 'number' || !Number.isSafeInteger(v)))
    ) invalid = true;
    const models = record?.models;
    if (
      !Array.isArray(models) ||
      models.some((value) => {
        const model = asRecord(value);
        if (!model || typeof model.name !== 'string') return true;
        if ((model.protocol !== undefined && typeof model.protocol !== 'string') || (model['from-protocol'] !== undefined && typeof model['from-protocol'] !== 'string')) return true;
        for (const key of ['match', 'not-match']) {
          if (model[key] !== undefined && (!Array.isArray(model[key]) || model[key].some((c) => !asRecord(c)))) return true;
        }
        for (const key of ['exist', 'not-exist']) {
          if (model[key] !== undefined && (!Array.isArray(model[key]) || model[key].some((p) => typeof p !== 'string'))) return true;
        }
        const headers = asRecord(model.headers);
        return model.headers !== undefined && (!headers || Object.values(headers).some((v) => typeof v !== 'string'));
      })
    ) invalid = true;

    const ruleNode = isSeq(rules) ? resolve(rules.items[index]) : undefined;
    const replacementNodes = get(ruleNode, 'replacements');
    if (
      !isSeq(replacementNodes) ||
      replacementNodes.items.some((node) => {
        const entry = resolve(node);
        if (!isMap(entry) || entry.items.some(({ key, value }) => !isStringOperand(key) || !isStringOperand(value))) return true;
        return entry.items.length !== 1 && !(entry.items.length === 2 && mapPair(entry, 'pattern') && mapPair(entry, 'replacement'));
      })
    ) invalid = true;

    const targetNode = get(ruleNode, 'target');
    const positionsNode = get(targetNode, 'positions');
    if (positionsNode !== undefined && (!isSeq(positionsNode) || positionsNode.items.some((n) => !isIntegerPosition(n)))) invalid = true;
    const pathsNode = get(targetNode, 'paths');
    const rawPaths = target?.paths;
    const paths = Array.isArray(rawPaths) ? rawPaths.map((p) => (typeof p === 'string' ? p : '')) : rawPaths === undefined ? undefined : [];
    if (
      paths !== undefined &&
      (!isSeq(pathsNode) || pathsNode.items.some((n) => !isStringOperand(resolve(n))) ||
        (target?.role !== undefined && typeof target.role !== 'string') ||
        Boolean(target?.role) || target?.all === true || (Array.isArray(target?.positions) && target.positions.length > 0))
    ) invalid = true;

    const replacements = record?.replacements;
    if (!Array.isArray(replacements)) invalid = true;
    return {
      id: `payload-replace-rule-${index}`,
      models: parsePayloadModelEntries(models, `replace-model-${index}`),
      target: {
        role: typeof target?.role === 'string' ? target.role : '',
        all: target?.all === true,
        positions: Array.isArray(target?.positions)
          ? target.positions.map(String).join(', ')
          : target?.positions === undefined ? '' : String(target.positions),
        ...(paths !== undefined && { paths }),
      },
      replacements: (Array.isArray(replacements) ? replacements : []).map((entry, entryIndex) => {
        const id = `replace-${index}-${entryIndex}`;
        const replacement = asRecord(entry);
        const pairs = Object.entries(replacement ?? {});
        if (pairs.length === 2 && typeof replacement?.pattern === 'string' && typeof replacement.replacement === 'string') {
          return { id, from: replacement.pattern, to: replacement.replacement, regex: true };
        }
        if (pairs.length !== 1 || typeof pairs[0]?.[1] !== 'string') invalid = true;
        return { id, from: pairs[0]?.[0] ?? '', to: typeof pairs[0]?.[1] === 'string' ? pairs[0][1] : '' };
      }),
      invalid: invalid || undefined,
    };
  });
}

export function parseVisualValuesFromYaml(yamlContent: string): VisualConfigValues {
  const document = parseDocument(yamlContent);
  if (document.errors.length > 0) throw new Error(document.errors[0]?.message ?? 'Invalid YAML');
  if (document.contents !== null && !isMap(document.contents)) throw new Error('The YAML document root must be a mapping.');

  // Single parse: derive plain JS view directly from the parsed YAML AST.
  const parsed = asRecord(document.toJS()) ?? {};
  const values: Record<string, unknown> = {};

  for (const { key, path, kind } of ADDITION_SPECS) {
    const raw = document.getIn(path);
    values[key] = kind === 'boolean' ? readConfigBoolean(raw, Boolean(DEFAULT_VISUAL_VALUES[key])) : String(raw ?? '');
  }
  const iceSeq = document.getIn(ICE_PATH, true);
  values[ICE_KEY] = isSeq(iceSeq)
    ? iceSeq.items.map((node, index): CodexLiveICEServerDraft => {
        const row = isMap(node) ? node.toJSON() : {};
        return {
          id: `ice-${index}`,
          urlsText: Array.isArray(row.urls) ? row.urls.join('\n') : '',
          username: String(row.username ?? ''),
          credential: String(row.credential ?? ''),
        };
      })
    : [];

  for (const { key, path, kind } of SERVER_SPECS) {
    const raw = document.getIn(path);
    values[key] =
      kind === 'list'
        ? isSeq(raw) ? cleanList(raw.items.flatMap((it) => (isScalar(it) && typeof it.value === 'string' ? [it.value] : []))) : []
        : kind === 'boolean'
          ? readConfigBoolean(raw, Boolean(DEFAULT_VISUAL_VALUES[key]))
          : typeof raw === 'string' ? raw : DEFAULT_VISUAL_VALUES[key];
  }

  for (const { key, path, kind, defaultBool } of STANDALONE_CORE_FIELDS) {
    const raw = readPathFromRecord(parsed, path);
    // Display the kernel default without rewriting an unchanged YAML scalar.
    values[key] = key === 'redisUsageQueueRetentionSeconds' && raw === 0
      ? '60'
      : readCoreField(raw, kind, defaultBool);
  }
  for (const { parent, fields } of GROUPED_CORE_FIELDS) {
    const rec = asRecord(readPathFromRecord(parsed, parent));
    for (const { key, leaf, kind } of fields) values[key] = readCoreField(rec?.[leaf], kind);
  }
  const remoteManagement = asRecord(parsed['management']) ?? asRecord(parsed['remote-management']);
  for (const { key, leaf, kind } of MGMT_FIELDS) values[key] = readCoreField(remoteManagement?.[leaf], kind);

  const requests = asRecord(parsed['requests']);
  const routing = asRecord(parsed['routing']);
  const payload = asRecord(requests?.['payload']);
  const streaming = asRecord(requests?.['streaming']);
  const plugins = asRecord(parsed['plugins']);
  const providers = asRecord(asRecord(parsed['oauth'])?.['providers']);
  const antigravity = asRecord(providers?.['antigravity']);
  const devin = asRecord(providers?.['devin']);

  Object.assign(values, {
    apiKeysText: parseApiKeysText(asRecord(parsed['access'])?.['api-keys']),
    pluginsEnabled: Boolean(plugins?.enabled),
    pluginStoreSources: parseStringList(plugins?.['store-sources']),
    pluginStoreAuth: parsePluginStoreAuthRules(plugins?.['store-auth']),
    disableImageGeneration: parseDisableImageGenerationMode(asRecord(parsed['multimedia'])?.['disable-image-generation']),
    antigravitySensitiveWordsReplace: parseSensitiveWordsReplace(antigravity?.['sensitive-words-replace']),
    antigravitySensitivePatternsReplace: parseSensitivePatternsReplace(antigravity?.['sensitive-patterns-replace']),
    devinSensitiveWordsReplace: parseSensitiveWordsReplace(devin?.['sensitive-words-replace']),
    devinSensitivePatternsReplace: parseSensitivePatternsReplace(devin?.['sensitive-patterns-replace']),
    antigravitySensitiveWords: parseStringList(antigravity?.['sensitive-words']),
    devinSensitiveWords: parseStringList(devin?.['sensitive-words']),
    antigravitySignatureCacheEnabled: Boolean(antigravity?.['signature-cache-enabled'] ?? true),
    quotaAntigravityCredits: Boolean(antigravity?.['antigravity-credits'] ?? false),
    routingStrategy: parseRoutingStrategy(routing?.strategy),
    routingSessionAffinity: Boolean(routing?.['session-affinity']),
    routingSessionAffinityTTL: typeof routing?.['session-affinity-ttl'] === 'string' ? routing['session-affinity-ttl'] : '',
    payloadDefaultRules: parsePayloadRules(payload?.default),
    payloadDefaultRawRules: parsePayloadRules(payload?.['default-raw'], true),
    payloadOverrideRules: parsePayloadRules(payload?.override),
    payloadOverrideRawRules: parsePayloadRules(payload?.['override-raw'], true),
    payloadFilterRules: parsePayloadFilterRules(payload?.filter),
    payloadReplaceRules: parsePayloadReplaceRules(payload?.replace, document),
    streaming: {
      keepaliveSeconds: String(streaming?.['keepalive-seconds'] ?? ''),
      bootstrapRetries: String(streaming?.['bootstrap-retries'] ?? ''),
      nonstreamKeepaliveInterval: String(requests?.['nonstream-keepalive-interval'] ?? ''),
    },
  });

  return values as VisualConfigValues;
}

// ---------- Serialization & AST sync ----------

function serializePayloadParamEntryValue(param: PayloadParamEntry): unknown {
  if (param.valueType === 'number') {
    const num = Number(param.value);
    return Number.isFinite(num) ? num : param.value;
  }
  if (param.valueType === 'boolean') return param.value === 'true';
  if (param.valueType === 'json') {
    try { return JSON.parse(param.value); } catch { return param.value; }
  }
  return param.value;
}

function serializePluginStoreAuthForYaml(rules: PluginStoreAuthRule[]): Array<Record<string, unknown>> {
  return rules
    .map((rule) => {
      const match = rule.match.trim();
      if (!match) return null;
      const item: Record<string, unknown> = { match, type: rule.type };
      const applyTo = cleanList(rule.applyTo);
      if (applyTo.length > 0) item['apply-to'] = applyTo;
      if (rule.tokenEnv.trim()) item['token-env'] = rule.tokenEnv.trim();
      if (rule.usernameEnv.trim()) item['username-env'] = rule.usernameEnv.trim();
      if (rule.passwordEnv.trim()) item['password-env'] = rule.passwordEnv.trim();
      if (rule.headerName.trim()) item['header-name'] = rule.headerName.trim();
      if (rule.headerValueEnv.trim()) item['header-value-env'] = rule.headerValueEnv.trim();
      if (rule.allowInsecure) item['allow-insecure'] = true;
      return item;
    })
    .filter((r): r is Record<string, unknown> => Boolean(r));
}

function syncConditionSequence(
  doc: YamlDocument,
  modelMap: YAMLMap,
  key: string,
  baseline: PayloadParamEntry[] | undefined,
  desired: PayloadParamEntry[] | undefined,
): void {
  if (equalOptionalArray(baseline, desired)) return;
  const entries = (desired ?? []).filter((e) => e.path.trim());
  if (entries.length === 0) {
    deleteMapValue(modelMap, key);
    return;
  }
  const seq = ensureSeqValue(doc, modelMap, key);
  const flattened: YAMLMap[] = [];
  seq.items.forEach((node, itemIndex) => {
    if (isMap(node)) {
      Object.keys(node.toJSON()).forEach((path) => {
        const pair = mapPair(node, path);
        if (!pair) return;
        const item = doc.createNode({}) as YAMLMap;
        item.flow = node.flow;
        item.items = [pair];
        if (pair === node.items[0]) {
          item.commentBefore = itemIndex === 0 ? seq.commentBefore : node.commentBefore;
          item.spaceBefore = node.spaceBefore;
        }
        if (pair === node.items[node.items.length - 1]) item.comment = node.comment;
        flattened.push(item);
      });
    } else if (isScalar(node) && typeof node.value === 'string') {
      const item = doc.createNode({ [node.value]: '' }) as YAMLMap;
      preserveNodeComments(node, item);
      if (itemIndex === 0) item.commentBefore = seq.commentBefore;
      flattened.push(item);
    }
  });
  const nodesById = new Map((baseline ?? []).map((e, i) => [e.id, flattened[i]]));
  const priorById = new Map((baseline ?? []).map((e) => [e.id, e]));
  const items = entries.map((entry) => {
    const item = nodesById.get(entry.id) ?? (doc.createNode({}) as YAMLMap);
    const prior = priorById.get(entry.id);
    const pair = item.items[0];
    if (pair) {
      if (isScalar(pair.key)) pair.key.value = entry.path.trim();
      else pair.key = doc.createNode(entry.path.trim());
      if (prior?.value !== entry.value || prior?.valueType !== entry.valueType) {
        updatePairValue(doc, pair, serializePayloadParamEntryValue(entry));
      }
    } else {
      item.items.push(doc.createPair(entry.path.trim(), serializePayloadParamEntryValue(entry)));
    }
    return item;
  });
  seq.items = items;
  seq.commentBefore = items[0]?.commentBefore;
  if (items[0]) items[0].commentBefore = undefined;
}

function syncPayloadModels(doc: YamlDocument, ruleMap: YAMLMap, baseline: PayloadRule['models'], desired: PayloadRule['models']): void {
  const models = desired.filter((m) => m.name.trim());
  const seq = ensureSeqValue(doc, ruleMap, 'models');
  const nodesById = new Map(baseline.map((m, i) => [m.id, seq.items[i]]));
  const priorById = new Map(baseline.map((m) => [m.id, m]));
  const items = models.map((model) => {
    const existing = nodesById.get(model.id);
    const modelMap = isMap(existing) ? existing : (doc.createNode({}) as YAMLMap);
    const prior = priorById.get(model.id);
    setMapValue(doc, modelMap, 'name', model.name.trim());
    if (model.protocol) setMapValue(doc, modelMap, 'protocol', model.protocol);
    else deleteMapValue(modelMap, 'protocol');
    if (model.fromProtocol) setMapValue(doc, modelMap, 'from-protocol', model.fromProtocol);
    else deleteMapValue(modelMap, 'from-protocol');

    const headers = model.headers?.filter((h) => h.name.trim()) ?? [];
    if (headers.length) {
      syncEntryMap(doc, ensureMapValue(doc, modelMap, 'headers'), prior?.headers ?? [], headers, (h) => h.name, (h) => h.value);
    } else deleteMapValue(modelMap, 'headers');

    syncConditionSequence(doc, modelMap, 'match', prior?.match, model.match);
    syncConditionSequence(doc, modelMap, 'not-match', prior?.notMatch, model.notMatch);
    syncStringSequence(doc, modelMap, 'exist', prior?.exist, model.exist);
    syncStringSequence(doc, modelMap, 'not-exist', prior?.notExist, model.notExist);
    return modelMap;
  });
  replaceSequenceItems(seq, items);
}

function syncPayloadRuleSequence(doc: YamlDocument, section: string, baseline: PayloadRule[], desired: PayloadRule[], rawValues: boolean): void {
  const payload = doc.getIn(['requests', 'payload'], true);
  if (!isMap(payload)) throw new Error('Expected payload map');
  const rules = desired.filter((r) => r.models.some((m) => m.name.trim()));
  if (rules.length === 0) { deleteMapValue(payload, section); return; }
  const seq = ensureSeqValue(doc, payload, section);
  const nodesById = new Map(baseline.map((r, i) => [r.id, seq.items[i]]));
  const priorById = new Map(baseline.map((r) => [r.id, r]));
  replaceSequenceItems(
    seq,
    rules.map((rule) => {
      const existing = nodesById.get(rule.id);
      const ruleMap = isMap(existing) ? existing : (doc.createNode({}) as YAMLMap);
      const prior = priorById.get(rule.id);
      syncPayloadModels(doc, ruleMap, prior?.models ?? [], rule.models);
      syncEntryMap(
        doc,
        ensureMapValue(doc, ruleMap, 'params'),
        prior?.params ?? [],
        rule.params,
        (p) => p.path,
        (p) => (rawValues ? p.value : serializePayloadParamEntryValue(p)),
      );
      return ruleMap;
    }),
  );
}

function syncPayloadReplaceSequence(doc: YamlDocument, baseline: PayloadReplaceRule[], desired: PayloadReplaceRule[]): void {
  const payload = doc.getIn(['requests', 'payload'], true);
  if (!isMap(payload)) throw new Error('Expected payload map');
  if (!desired.length) { deleteMapValue(payload, 'replace'); return; }
  const seq = ensureSeqValue(doc, payload, 'replace');
  const nodes = new Map(baseline.map((r, i) => [r.id, seq.items[i]]));
  const priorById = new Map(baseline.map((r) => [r.id, r]));
  replaceSequenceItems(
    seq,
    desired.map((rule) => {
      const existing = nodes.get(rule.id);
      const node = isMap(existing) ? existing : (doc.createNode({}) as YAMLMap);
      const prior = priorById.get(rule.id);
      syncPayloadModels(doc, node, prior?.models ?? [], rule.models);
      const target = ensureMapValue(doc, node, 'target');
      const { paths, role, all, positions } = rule.target;
      if (paths !== undefined) {
        for (const k of ['role', 'all', 'positions']) deleteMapValue(target, k);
        if (!mapPair(target, 'paths') || !deepEqual(prior?.target.paths, paths)) {
          syncStringSequence(doc, target, 'paths', prior?.target.paths, paths, (p) => p);
        }
      } else {
        deleteMapValue(target, 'paths');
        setMapValue(doc, target, 'role', role);
        setMapValue(doc, target, 'all', all);
        if (all) deleteMapValue(target, 'positions');
        else if (prior?.target.positions !== positions || !mapPair(target, 'positions')) {
          setMapValue(doc, target, 'positions', positions.split(',').map(Number));
        }
      }
      const replacements = ensureSeqValue(doc, node, 'replacements');
      const entryNodes = new Map((prior?.replacements ?? []).map((e, i) => [e.id, replacements.items[i]]));
      replaceSequenceItems(
        replacements,
        rule.replacements.map((entry) => {
          const existingEntry = entryNodes.get(entry.id);
          const map = isMap(existingEntry) ? existingEntry : (doc.createNode({}) as YAMLMap);
          if (entry.regex) {
            if (map.items.length !== 2) map.items = [];
            setMapValue(doc, map, 'pattern', entry.from);
            setMapValue(doc, map, 'replacement', entry.to);
            return map;
          }
          const pair = map.items[0];
          if (pair) {
            if (isScalar(pair.key)) pair.key.value = entry.from;
            else pair.key = doc.createNode(entry.from);
            updatePairValue(doc, pair, entry.to);
            map.items = [pair];
          } else map.items.push(doc.createPair(entry.from, entry.to));
          return map;
        }),
      );
      return node;
    }),
  );
}

function syncPayloadFilterSequence(doc: YamlDocument, baseline: PayloadFilterRule[], desired: PayloadFilterRule[]): void {
  const payload = doc.getIn(['requests', 'payload'], true);
  if (!isMap(payload)) throw new Error('Expected payload map');
  const rules = desired.filter((r) => r.models.some((m) => m.name.trim()));
  if (rules.length === 0) { deleteMapValue(payload, 'filter'); return; }
  const seq = ensureSeqValue(doc, payload, 'filter');
  const nodesById = new Map(baseline.map((r, i) => [r.id, seq.items[i]]));
  const priorById = new Map(baseline.map((r) => [r.id, r]));
  replaceSequenceItems(
    seq,
    rules.map((rule) => {
      const existing = nodesById.get(rule.id);
      const ruleMap = isMap(existing) ? existing : (doc.createNode({}) as YAMLMap);
      const prior = priorById.get(rule.id);
      syncPayloadModels(doc, ruleMap, prior?.models ?? [], rule.models);
      syncStringSequence(doc, ruleMap, 'params', prior?.params, rule.params);
      return ruleMap;
    }),
  );
}

function writeVisualServer(
  doc: YamlDocument,
  values: VisualConfigValues,
  dirty: ReadonlySet<string>,
  sourceYaml: string,
  serverYaml: string,
  guard: boolean,
): void {
  let source: YamlDocument | null = null;
  let latestYaml: string | null = null;
  for (const { key, path, kind } of SERVER_SPECS) {
    if (!dirty.has(key)) continue;
    const value = values[key];
    if (kind === 'list' && Array.isArray(value)) {
      if (!source) {
        source = parseDocument(sourceYaml);
        latestYaml = doc.toString();
      }
      const old = source.getIn(path, true);
      const seq = isSeq(old) ? old : (source.createNode([]) as YAMLSeq);
      const buckets = new Map<string, Node[]>();
      for (const item of seq.items as Node[]) {
        if (isScalar(item) && typeof item.value === 'string') {
          const list = buckets.get(item.value);
          if (list) list.push(item);
          else buckets.set(item.value, [item]);
        }
      }
      seq.items = cleanList(value).map((text) => buckets.get(text)?.shift() ?? source!.createNode(text));
      ensureParents(source, path);
      source.setIn(path, seq);
      if (guard) assertConfigListsUnchanged(serverYaml, source.toString(), latestYaml!, [path]);
      ensureParents(doc, path);
      doc.setIn(path, seq);
    } else {
      ensureParents(doc, path);
      const old = doc.getIn(path, true);
      const desired = typeof value === 'string' ? value.trim() : value;
      if (isScalar(old)) old.value = desired;
      else doc.setIn(path, desired);
    }
  }
}

function writeICEServers(
  doc: YamlDocument,
  sourceYaml: string,
  serverYaml: string,
  baseline: CodexLiveICEServerDraft[],
  desired: CodexLiveICEServerDraft[],
  guard: boolean,
): void {
  const source = parseDocument(sourceYaml);
  const seq = source.getIn(ICE_PATH, true);
  const nodes = new Map(baseline.map((row, i) => [row.id, isSeq(seq) ? seq.items[i] : undefined]));
  const priorById = new Map(baseline.map((row) => [row.id, row]));
  const rows = desired.map((row) => {
    const node = nodes.get(row.id);
    const map = isMap(node) ? node : (source.createNode({}) as YAMLMap);
    const prior = priorById.get(row.id);
    for (const [key, value, unchanged] of [
      ['urls', iceURLs(row.urlsText), prior?.urlsText === row.urlsText],
      ['username', row.username, prior?.username === row.username],
      ['credential', row.credential, prior?.credential === row.credential],
    ] as const) {
      if (unchanged) continue;
      const old = map.get(key, true);
      if (isScalar(old) && typeof value === 'string') old.value = value;
      else {
        const replacement = source.createNode(value);
        if (isMap(old) || isSeq(old) || isScalar(old)) preserveNodeComments(old, replacement);
        map.set(key, replacement);
      }
    }
    return map;
  });
  ensureParents(source, ICE_PATH);
  if (isSeq(seq)) {
    const first = seq.items[0];
    if (isMap(first)) first.commentBefore = seq.commentBefore;
    seq.items = rows;
    seq.commentBefore = rows[0]?.commentBefore;
    if (rows[0]) rows[0].commentBefore = undefined;
  } else source.setIn(ICE_PATH, source.createNode(rows));
  if (guard) assertConfigListsUnchanged(serverYaml, source.toString(), doc.toString(), [ICE_PATH]);
  ensureParents(doc, ICE_PATH);
  doc.setIn(ICE_PATH, source.getIn(ICE_PATH, true));
}

// ---------- Rebase ID alignment (O(N) via signature buckets) ----------

const withoutEditorIds = (value: unknown): string =>
  JSON.stringify(value, (key, item: unknown) => (key === 'id' ? undefined : item));

function alignRebasedEntries<T extends { id: string }>(
  baseline: T[],
  draft: T[],
  identity: (entry: T) => string,
  alignChildren: (entry: T, prior: T | undefined) => T = (entry) => entry,
): T[] {
  const used = new Set<number>();
  const matches = new Map<number, number>();
  for (const keyFn of [withoutEditorIds, identity]) {
    const buckets = new Map<string, number[]>();
    baseline.forEach((entry, index) => {
      if (used.has(index)) return;
      const sig = keyFn(entry);
      const list = buckets.get(sig);
      if (list) list.push(index);
      else buckets.set(sig, [index]);
    });
    draft.forEach((entry, index) => {
      if (matches.has(index)) return;
      const bucket = buckets.get(keyFn(entry));
      const match = bucket?.shift();
      if (match !== undefined) {
        matches.set(index, match);
        used.add(match);
      }
    });
  }
  return draft.map((entry, index) => {
    const match = matches.get(index);
    const prior = match === undefined ? undefined : baseline[match];
    return alignChildren({ ...entry, id: prior?.id ?? `rebase-new-${entry.id}` }, prior);
  });
}

function alignRebasedModels(draft: PayloadRule['models'], baseline: PayloadRule['models']): PayloadRule['models'] {
  return alignRebasedEntries(
    baseline,
    draft,
    (m) => `${m.name}\0${m.protocol ?? ''}\0${m.fromProtocol ?? ''}`,
    (m, prior) => ({
      ...m,
      headers: alignRebasedEntries(prior?.headers ?? [], m.headers ?? [], (e) => e.name),
      match: alignRebasedEntries(prior?.match ?? [], m.match ?? [], (e) => e.path),
      notMatch: alignRebasedEntries(prior?.notMatch ?? [], m.notMatch ?? [], (e) => e.path),
    }),
  );
}

function alignRebasedValues(baseline: VisualConfigValues, draft: VisualConfigValues): VisualConfigValues {
  const ruleIdentity = (r: PayloadRule | PayloadFilterRule | PayloadReplaceRule) =>
    r.models.map((m) => `${m.name}\0${m.protocol ?? ''}\0${m.fromProtocol ?? ''}`).join('\x01');
  const alignRules = (prior: PayloadRule[], rules: PayloadRule[]) =>
    alignRebasedEntries(prior, rules, ruleIdentity, (rule, orig) => ({
      ...rule,
      models: alignRebasedModels(rule.models, orig?.models ?? []),
      params: alignRebasedEntries(orig?.params ?? [], rule.params, (p) => p.path),
    }));
  return {
    ...draft,
    [ICE_KEY]: alignRebasedEntries(baseline[ICE_KEY], draft[ICE_KEY], (r) => r.urlsText),
    payloadDefaultRules: alignRules(baseline.payloadDefaultRules, draft.payloadDefaultRules),
    payloadDefaultRawRules: alignRules(baseline.payloadDefaultRawRules, draft.payloadDefaultRawRules),
    payloadOverrideRules: alignRules(baseline.payloadOverrideRules, draft.payloadOverrideRules),
    payloadOverrideRawRules: alignRules(baseline.payloadOverrideRawRules, draft.payloadOverrideRawRules),
    payloadReplaceRules: alignRebasedEntries(baseline.payloadReplaceRules, draft.payloadReplaceRules, ruleIdentity, (rule, orig) => ({
      ...rule,
      models: alignRebasedModels(rule.models, orig?.models ?? []),
      replacements: alignRebasedEntries(orig?.replacements ?? [], rule.replacements, (e) => e.from),
    })),
    payloadFilterRules: alignRebasedEntries(baseline.payloadFilterRules, draft.payloadFilterRules, ruleIdentity, (rule, orig) => ({
      ...rule,
      models: alignRebasedModels(rule.models, orig?.models ?? []),
    })),
    pluginStoreAuth: alignRebasedEntries(baseline.pluginStoreAuth, draft.pluginStoreAuth, (r) => r.match),
  };
}

// ---------- Reducer & Hook ----------

type VisualConfigState = {
  baselineYaml: string;
  visualValues: VisualConfigValues;
  baselineValues: VisualConfigValues;
  dirtyFields: Set<string>;
  visualParseError: string | null;
  rebasedPayload: { yaml: string; serverYaml: string; values: VisualConfigValues } | null;
};

type VisualConfigAction =
  | { type: 'load_success'; yaml: string; values: VisualConfigValues }
  | { type: 'rebase_success'; baseline: VisualConfigValues; draft: VisualConfigValues; draftYaml: string; serverYaml: string }
  | { type: 'load_error'; error: string }
  | { type: 'set_values'; values: Partial<VisualConfigValues> };

function getNextDirtyFields(
  current: Set<string>,
  patch: Partial<VisualConfigValues>,
  next: VisualConfigValues,
  base: VisualConfigValues,
): Set<string> {
  const dirty = new Set(current);
  const setDirty = (key: string, equal: boolean) => {
    if (equal) dirty.delete(key);
    else dirty.add(key);
  };
  for (const { key } of SERVER_SPECS) {
    if (hasOwn(patch, key)) setDirty(key, deepEqual(next[key], base[key]));
  }
  for (const key of SCALAR_DIRTY_KEYS) {
    if (hasOwn(patch, key)) setDirty(key, next[key] === base[key]);
  }
  if (hasOwn(patch, ICE_KEY)) setDirty(ICE_KEY, deepEqual(next[ICE_KEY], base[ICE_KEY], true));
  for (const [field] of SENSITIVE_REPLACEMENT_FIELDS) {
    if (hasOwn(patch, field)) setDirty(field, deepEqual(next[field], base[field]));
  }
  for (const key of ['pluginStoreSources', 'antigravitySensitiveWords', 'devinSensitiveWords'] as const) {
    if (hasOwn(patch, key)) setDirty(key, deepEqual(next[key], base[key]));
  }
  if (hasOwn(patch, 'pluginStoreAuth')) setDirty('pluginStoreAuth', deepEqual(next.pluginStoreAuth, base.pluginStoreAuth, true));
  for (const key of ['payloadDefaultRules', 'payloadDefaultRawRules', 'payloadOverrideRules', 'payloadOverrideRawRules'] as const) {
    if (hasOwn(patch, key)) setDirty(key, arePayloadRulesEqual(next[key], base[key]));
  }
  if (hasOwn(patch, 'payloadReplaceRules')) setDirty('payloadReplaceRules', deepEqual(next.payloadReplaceRules, base.payloadReplaceRules, true));
  if (hasOwn(patch, 'payloadFilterRules')) setDirty('payloadFilterRules', arePayloadFilterRulesEqual(next.payloadFilterRules, base.payloadFilterRules));
  if (patch.streaming) {
    for (const sub of ['keepaliveSeconds', 'bootstrapRetries', 'nonstreamKeepaliveInterval'] as const) {
      if (hasOwn(patch.streaming, sub)) setDirty(`streaming.${sub}`, next.streaming[sub] === base.streaming[sub]);
    }
  }
  return dirty;
}

function createInitialVisualConfigState(initialYaml: string): VisualConfigState {
  const initialValues = parseVisualValuesFromYaml(initialYaml);
  return {
    baselineYaml: initialYaml,
    visualValues: initialValues,
    baselineValues: deepClone(initialValues),
    dirtyFields: new Set(),
    visualParseError: null,
    rebasedPayload: null,
  };
}

function visualConfigReducer(state: VisualConfigState, action: VisualConfigAction): VisualConfigState {
  switch (action.type) {
    case 'load_success':
      return {
        baselineYaml: action.yaml,
        visualValues: action.values,
        baselineValues: deepClone(action.values),
        rebasedPayload: null,
        dirtyFields: new Set(),
        visualParseError: null,
      };
    case 'rebase_success': {
      const values = alignRebasedValues(action.baseline, action.draft);
      return {
        baselineYaml: action.serverYaml,
        visualValues: values,
        baselineValues: action.baseline,
        rebasedPayload: { yaml: action.draftYaml, serverYaml: action.serverYaml, values: deepClone(values) },
        dirtyFields: getNextDirtyFields(new Set(), values, values, action.baseline),
        visualParseError: null,
      };
    }
    case 'load_error':
      return { ...state, visualParseError: action.error };
    case 'set_values': {
      const nextValues: VisualConfigValues = {
        ...state.visualValues,
        ...action.values,
        ...(action.values.streaming ? { streaming: { ...state.visualValues.streaming, ...action.values.streaming } } : null),
      };
      return {
        ...state,
        visualValues: nextValues,
        dirtyFields: getNextDirtyFields(state.dirtyFields, action.values, nextValues, state.baselineValues),
      };
    }
    default:
      return state;
  }
}

export function useVisualConfig(initialYaml: string, requireRetention = false) {
  const [state, dispatch] = useReducer(visualConfigReducer, initialYaml, createInitialVisualConfigState);
  const { visualValues, baselineValues, baselineYaml, visualParseError, dirtyFields, rebasedPayload } = state;
  const visualDirty = dirtyFields.size > 0;
  const visualValidationErrors = useMemo(() => getVisualConfigValidationErrors(visualValues, dirtyFields, requireRetention), [visualValues, dirtyFields, requireRetention]);
  const visualHasPayloadValidationErrors = useMemo(
    () =>
      visualValues.payloadReplaceRules.some((r) => Boolean(getPayloadReplaceValidationError(r))) ||
      hasPayloadParamValidationErrors(visualValues.payloadDefaultRules) ||
      hasPayloadParamValidationErrors(visualValues.payloadDefaultRawRules) ||
      hasPayloadParamValidationErrors(visualValues.payloadOverrideRules) ||
      hasPayloadParamValidationErrors(visualValues.payloadOverrideRawRules),
    [
      visualValues.payloadReplaceRules,
      visualValues.payloadDefaultRules,
      visualValues.payloadDefaultRawRules,
      visualValues.payloadOverrideRules,
      visualValues.payloadOverrideRawRules,
    ],
  );

  const loadVisualValuesFromYaml = useCallback((yamlContent: string) => {
    try {
      dispatch({ type: 'load_success', values: parseVisualValuesFromYaml(yamlContent), yaml: yamlContent });
      return { ok: true as const };
    } catch (error: unknown) {
      const message = error instanceof Error ? error.message : 'Invalid YAML';
      dispatch({ type: 'load_error', error: message });
      return { ok: false as const, error: message };
    }
  }, []);

  const rebaseVisualValuesFromYaml = useCallback((serverYaml: string, draftYaml: string) => {
    try {
      dispatch({
        type: 'rebase_success',
        baseline: parseVisualValuesFromYaml(serverYaml),
        draft: parseVisualValuesFromYaml(draftYaml),
        draftYaml,
        serverYaml,
      });
      return { ok: true as const };
    } catch (error: unknown) {
      return { ok: false as const, error: error instanceof Error ? error.message : 'Invalid YAML' };
    }
  }, []);

  const applyVisualChangesToYaml = useCallback(
    (currentYaml: string, target: 'server' | 'draft' = 'server'): string => {
      if (visualValues.payloadReplaceRules.some((r) => getPayloadReplaceValidationError(r))) {
        throw new Error('Invalid payload.replace rules');
      }
      try {
        const doc = parseDocument(currentYaml);
        if (doc.errors.length > 0) return currentYaml;
        if (!isMap(doc.contents)) doc.contents = doc.createNode({}) as unknown as typeof doc.contents;

        const payloadBaseline = rebasedPayload?.values ?? baselineValues;
        if (rebasedPayload && hasPayloadDirtyFields(dirtyFields)) {
          const draftDoc = parseDocument(rebasedPayload.yaml);
          PAYLOAD_DIRTY_FIELDS.forEach((field, index) => {
            if (!dirtyFields.has(field)) return;
            const path = ['requests', 'payload', PAYLOAD_SECTIONS[index]];
            const node = draftDoc.getIn(path, true);
            if (node) {
              ensureMapInDoc(doc, ['requests']);
              ensureMapInDoc(doc, ['requests', 'payload']);
              doc.setIn(path, node);
            } else if (doc.hasIn(path)) deletePathInDoc(doc, path);
          });
        }

        const values = visualValues;
        for (const { key, path, kind } of ADDITION_SPECS) {
          if (!dirtyFields.has(key)) continue;
          const value = values[key];
          if (typeof value === 'string' && !value.trim()) { doc.deleteIn(path); continue; }
          if (kind === 'integer' && getIntegerError(String(value))) continue;
          ensureParents(doc, path);
          doc.setIn(path, kind === 'integer' ? Number(value) : value);
        }

        writeVisualServer(doc, values, dirtyFields, rebasedPayload?.yaml ?? baselineYaml, rebasedPayload?.serverYaml ?? baselineYaml, target === 'server');

        if (dirtyFields.has(ICE_KEY)) {
          writeICEServers(doc, rebasedPayload?.yaml ?? baselineYaml, rebasedPayload?.serverYaml ?? baselineYaml, payloadBaseline[ICE_KEY], values[ICE_KEY], target === 'server');
        }

        const routingNode = doc.getIn(['routing'], true);
        if (isScalar(routingNode) && routingNode.value === null && ROUTING_FIELDS_SET.some((f) => dirtyFields.has(f))) {
          ensureMapInDoc(doc, ['routing']);
        }

        for (const { key, path, kind } of STANDALONE_CORE_FIELDS) {
          if (dirtyFields.has(key)) writeCoreField(doc, path, kind, values[key]);
        }

        for (const { parent, fields } of GROUPED_CORE_FIELDS) {
          if (!fields.some((f) => dirtyFields.has(f.key))) continue;
          ensureMapInDoc(doc, parent);
          for (const { key, leaf, kind } of fields) {
            if (dirtyFields.has(key)) writeCoreField(doc, [...parent, leaf], kind, values[key]);
          }
          deleteIfMapEmpty(doc, parent);
        }

        if (MGMT_FIELDS.some((f) => dirtyFields.has(f.key))) {
          const mgmtSection = !isMap(doc.get('management', true)) && isMap(doc.get('remote-management', true)) ? 'remote-management' : 'management';
          ensureMapInDoc(doc, [mgmtSection]);
          for (const { key, leaf, kind } of MGMT_FIELDS) {
            if (dirtyFields.has(key)) writeCoreField(doc, [mgmtSection, leaf], kind, values[key]);
          }
          deleteIfMapEmpty(doc, [mgmtSection]);
        }

        if (dirtyFields.has('apiKeysText')) {
          const apiKeys = cleanList(values.apiKeysText.split('\n'));
          if (apiKeys.length > 0) doc.setIn(['access', 'api-keys'], apiKeys);
          else if (docHas(doc, ['access', 'api-keys'])) doc.deleteIn(['access', 'api-keys']);
        }

        if (dirtyFields.has('pluginsEnabled') || dirtyFields.has('pluginStoreSources') || dirtyFields.has('pluginStoreAuth')) {
          ensureMapInDoc(doc, ['plugins']);
          if (dirtyFields.has('pluginsEnabled')) doc.setIn(['plugins', 'enabled'], values.pluginsEnabled);
          if (dirtyFields.has('pluginStoreSources')) setStringListInDoc(doc, ['plugins', 'store-sources'], values.pluginStoreSources);
          if (dirtyFields.has('pluginStoreAuth')) {
            const storeAuth = serializePluginStoreAuthForYaml(values.pluginStoreAuth);
            if (storeAuth.length > 0) doc.setIn(['plugins', 'store-auth'], storeAuth);
            else if (docHas(doc, ['plugins', 'store-auth'])) doc.deleteIn(['plugins', 'store-auth']);
          }
          deleteIfMapEmpty(doc, ['plugins']);
        }

        if (dirtyFields.has('disableImageGeneration')) {
          setDisableImageGenerationInDoc(doc, ['multimedia', 'disable-image-generation'], values.disableImageGeneration);
        }

        for (const [field, provider, key] of SENSITIVE_REPLACEMENT_FIELDS) {
          if (!dirtyFields.has(field)) continue;
          const path = ['oauth', 'providers', provider];
          const desired = values[field];
          if (Object.keys(desired).length === 0) {
            if (doc.hasIn([...path, key])) deletePathInDoc(doc, [...path, key]);
            continue;
          }
          ensureMapInDoc(doc, path);
          const providerMap = doc.getIn(path, true);
          if (!isMap(providerMap)) continue;
          if (Array.isArray(desired)) {
            const seq = ensureSeqValue(doc, providerMap, key);
            const buckets = new Map<string, YAMLMap[]>();
            for (const node of seq.items) {
              if (isMap(node)) {
                const pat = String(node.get('pattern') ?? '');
                const list = buckets.get(pat);
                if (list) list.push(node);
                else buckets.set(pat, [node]);
              }
            }
            const items = desired.map((rule) => {
              const node = buckets.get(rule.pattern)?.shift() ?? (doc.createNode(rule) as YAMLMap);
              setMapValue(doc, node, 'pattern', rule.pattern);
              setMapValue(doc, node, 'replacement', rule.replacement);
              return node;
            });
            replaceSequenceItems(seq, items);
          } else {
            const map = ensureMapValue(doc, providerMap, key);
            map.items = map.items.filter((pair) => hasOwn(desired, String(isScalar(pair.key) ? pair.key.value : pair.key)));
            for (const [word, replacement] of Object.entries(desired)) setMapValue(doc, map, word, replacement);
          }
        }

        if (dirtyFields.has('antigravitySensitiveWords')) {
          ensureMapInDoc(doc, ['oauth', 'providers', 'antigravity']);
          setStringListInDoc(doc, ['oauth', 'providers', 'antigravity', 'sensitive-words'], values.antigravitySensitiveWords);
          deleteIfMapEmpty(doc, ['oauth', 'providers', 'antigravity']);
        }
        if (dirtyFields.has('devinSensitiveWords')) {
          ensureMapInDoc(doc, ['oauth', 'providers', 'devin']);
          const devin = doc.getIn(['oauth', 'providers', 'devin'], true);
          if (isMap(devin)) syncStringSequence(doc, devin, 'sensitive-words', baselineValues.devinSensitiveWords, values.devinSensitiveWords);
          deleteIfMapEmpty(doc, ['oauth', 'providers', 'devin']);
        }
        if (dirtyFields.has('antigravitySignatureCacheEnabled')) {
          const p = ['oauth', 'providers', 'antigravity', 'signature-cache-enabled'];
          if (docHas(doc, p) || !values.antigravitySignatureCacheEnabled) doc.setIn(p, values.antigravitySignatureCacheEnabled);
        }
        if (dirtyFields.has('quotaAntigravityCredits')) {
          ensureMapInDoc(doc, ['oauth', 'providers', 'antigravity']);
          doc.setIn(['oauth', 'providers', 'antigravity', 'antigravity-credits'], values.quotaAntigravityCredits);
        }

        if (dirtyFields.has('routingStrategy') || dirtyFields.has('routingSessionAffinity') || dirtyFields.has('routingSessionAffinityTTL')) {
          ensureMapInDoc(doc, ['routing']);
          if (dirtyFields.has('routingStrategy')) doc.setIn(['routing', 'strategy'], values.routingStrategy);
          if (dirtyFields.has('routingSessionAffinity')) doc.setIn(['routing', 'session-affinity'], values.routingSessionAffinity);
          if (dirtyFields.has('routingSessionAffinityTTL')) setStringInDoc(doc, ['routing', 'session-affinity-ttl'], values.routingSessionAffinityTTL);
          deleteIfMapEmpty(doc, ['routing']);
        }

        if (dirtyFields.has('streaming.keepaliveSeconds') || dirtyFields.has('streaming.bootstrapRetries')) {
          ensureMapInDoc(doc, ['requests', 'streaming']);
          if (dirtyFields.has('streaming.keepaliveSeconds')) setIntFromStringInDoc(doc, ['requests', 'streaming', 'keepalive-seconds'], values.streaming?.keepaliveSeconds);
          if (dirtyFields.has('streaming.bootstrapRetries')) setIntFromStringInDoc(doc, ['requests', 'streaming', 'bootstrap-retries'], values.streaming?.bootstrapRetries);
          deleteIfMapEmpty(doc, ['requests', 'streaming']);
        }
        if (dirtyFields.has('streaming.nonstreamKeepaliveInterval')) {
          setIntFromStringInDoc(doc, ['requests', 'nonstream-keepalive-interval'], values.streaming?.nonstreamKeepaliveInterval);
        }

        if (hasPayloadDirtyFields(dirtyFields)) {
          ensureMapInDoc(doc, ['requests', 'payload']);
          if (dirtyFields.has('payloadDefaultRules')) syncPayloadRuleSequence(doc, 'default', payloadBaseline.payloadDefaultRules, values.payloadDefaultRules, false);
          if (dirtyFields.has('payloadDefaultRawRules')) syncPayloadRuleSequence(doc, 'default-raw', payloadBaseline.payloadDefaultRawRules, values.payloadDefaultRawRules, true);
          if (dirtyFields.has('payloadOverrideRules')) syncPayloadRuleSequence(doc, 'override', payloadBaseline.payloadOverrideRules, values.payloadOverrideRules, false);
          if (dirtyFields.has('payloadOverrideRawRules')) syncPayloadRuleSequence(doc, 'override-raw', payloadBaseline.payloadOverrideRawRules, values.payloadOverrideRawRules, true);
          if (dirtyFields.has('payloadReplaceRules')) syncPayloadReplaceSequence(doc, payloadBaseline.payloadReplaceRules, values.payloadReplaceRules);
          if (dirtyFields.has('payloadFilterRules')) syncPayloadFilterSequence(doc, payloadBaseline.payloadFilterRules, values.payloadFilterRules);
          deleteIfMapEmpty(doc, ['requests', 'payload']);
        }

        const draftYaml = doc.toString({ indent: 2, lineWidth: 120, minContentWidth: 0 });
        if (target === 'server' && rebasedPayload && hasPayloadDirtyFields(dirtyFields)) {
          const paths = PAYLOAD_DIRTY_FIELDS.flatMap((f, i) => (dirtyFields.has(f) ? [['requests', 'payload', PAYLOAD_SECTIONS[i]]] : []));
          assertConfigListsUnchanged(rebasedPayload.serverYaml, draftYaml, currentYaml, paths);
        }
        return draftYaml;
      } catch (error) {
        if (error instanceof ConfigDraftConflictError) throw error;
        return currentYaml;
      }
    },
    [baselineValues, baselineYaml, dirtyFields, visualValues, rebasedPayload],
  );

  const setVisualValues = useCallback((newValues: Partial<VisualConfigValues>) => {
    dispatch({ type: 'set_values', values: newValues });
  }, []);

  return {
    visualValues,
    visualDirty,
    visualDirtyFields: dirtyFields as ReadonlySet<string>,
    visualParseError,
    visualValidationErrors,
    visualHasPayloadValidationErrors,
    loadVisualValuesFromYaml,
    rebaseVisualValuesFromYaml,
    applyVisualChangesToYaml,
    setVisualValues,
  };
}

export const VISUAL_CONFIG_PROTOCOL_OPTIONS = [
  { value: '', labelKey: 'config_management.visual.payload_rules.provider_default', defaultLabel: 'Default' },
  { value: 'openai', labelKey: 'config_management.visual.payload_rules.provider_openai', defaultLabel: 'OpenAI' },
  { value: 'openai-response', labelKey: 'config_management.visual.payload_rules.provider_openai_response', defaultLabel: 'OpenAI Response' },
  { value: 'gemini', labelKey: 'config_management.visual.payload_rules.provider_gemini', defaultLabel: 'Gemini' },
  { value: 'claude', labelKey: 'config_management.visual.payload_rules.provider_claude', defaultLabel: 'Claude' },
  { value: 'codex', labelKey: 'config_management.visual.payload_rules.provider_codex', defaultLabel: 'Codex' },
  { value: 'antigravity', labelKey: 'config_management.visual.payload_rules.provider_antigravity', defaultLabel: 'Antigravity' },
] as const;

export const VISUAL_CONFIG_PAYLOAD_VALUE_TYPE_OPTIONS = [
  { value: 'string', labelKey: 'config_management.visual.payload_rules.value_type_string', defaultLabel: 'String' },
  { value: 'number', labelKey: 'config_management.visual.payload_rules.value_type_number', defaultLabel: 'Number' },
  { value: 'boolean', labelKey: 'config_management.visual.payload_rules.value_type_boolean', defaultLabel: 'Boolean' },
  { value: 'json', labelKey: 'config_management.visual.payload_rules.value_type_json', defaultLabel: 'JSON' },
] as const satisfies ReadonlyArray<{ value: PayloadParamValueType; labelKey: string; defaultLabel: string }>;
