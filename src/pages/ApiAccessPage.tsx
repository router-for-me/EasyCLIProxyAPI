import { type CSSProperties, FormEvent, memo, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { closestCenter, DndContext, KeyboardSensor, PointerSensor, useSensor, useSensors, type DragEndEvent } from '@dnd-kit/core';
import { sortableKeyboardCoordinates, SortableContext, useSortable, verticalListSortingStrategy } from '@dnd-kit/sortable';
import { CSS as DndCss } from '@dnd-kit/utilities';
import { Edit3, Filter, GripVertical, LoaderCircle, Plus, RefreshCw, Trash2, X } from 'lucide-react';
import claudeIcon from '../assets/icons/claude.svg';
import codexIcon from '../assets/icons/codex.svg';
import deepseekIcon from '../assets/icons/deepseek.svg';
import geminiIcon from '../assets/icons/gemini.svg';
import grokIcon from '../assets/icons/grok.svg';
import metaIcon from '../assets/icons/meta.svg';
import openaiIcon from '../assets/icons/openai-light.svg';
import vertexIcon from '../assets/icons/vertex.svg';
import zaiIcon from '../assets/icons/zai.svg';
import { FloatingNotice, InlineNotice, MessageNotice, useAppNotice } from '../appNotice';
import { Button } from '../components/Button';
import { useConfirmation } from '../components/ConfirmationDialog';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { ModelSelectionPanel } from '../components/ModelSelectionPanel';
import { ProviderGroupKeysEditor } from '../components/ProviderGroupKeysEditor';
import { ProviderGroupTemplateFields, ProviderKeyTemplateFields, ProviderModelFields } from '../components/ProviderTemplateFields';
import { SearchInput } from '../components/SearchInput';
import { Select } from '../components/Select';
import { ResourceSkeleton } from '../components/Skeleton';
import { Switch } from '../components/Switch';
import { AdvancedSettingsGroup } from '../components/api-access/AdvancedSettingsGroup';
import { ProviderSponsorSection } from '../components/api-access/ProviderSponsorSection';
import { getCurrentLocale, translate, useI18n } from '../i18n';
import { providerText } from '../i18n/providerTemplate';
import type { MessageKey } from '../i18n/resources';
import { resolveApiAccessRemarks, saveApiAccessRemark, type ApiAccessRemarkLocator, type ProviderSection } from '../services/apiAccessRemarks';
import { isRecord, maskSecret, providerGroupsApi, readBoolean, readNumber, readString } from '../services/managementApi';
import { DEEPSEEK_BASE_URL, fetchModels, mergeModelOptions, modelSearchText, modelsFromRecord, normalizeBaseUrl, reconcileModelSelection, usableModelAlias, type ModelOption, type ModelProvider } from '../services/modelService';
import { modelMatchesRule } from '../services/oauthModels';
import { appendProviderEntry, locateProviderEntry, providerEntries, removeProviderEntry, reorderProviderEntries, updateProviderEntry, type ProviderEntrySource } from '../services/providerEntries';
import { cleanProviderGroup, deepEqual, effectiveProviderKey, providerGroupIdentity, providerGroupKeys, providerGroupStatus, providerKeyDraft, providerKeyIsDisabled, serializeProviderKey, validateProviderGroupKeys, validateProviderTemplateRecord, type ProviderKeyDraft } from '../services/providerGroups';
import { cancelHealthProbes, checkProviderModelHealth, checkProviderModelsHealth, createHealthProbeGroup, mergeProviderHealthModels, PROVIDER_HEALTH_TIMEOUT_MS, raceWithAbortAndTimeout, type ProviderHealthCheckOptions, type ProviderModelHealthResult } from '../services/providerHealthCheck';
import { normalizeProviderModels } from '../services/providerModels';
import { normalizeProviderProxyUrl } from '../services/providerProxy';
import { isZaiCodingPlanRecord, ZAI_CODING_PLAN_BASE_URL } from '../services/zaiQuota';
import '../styles/api-access-page.css';
import '../styles/providers-shared.css';
import '../styles/responsive-providers.css';

export type { ApiAccessRemarkLocator, ProviderSection } from '../services/apiAccessRemarks';
export type ProviderCategory = ProviderSection | 'deepseek' | 'zai';
export const OPENAI_THINKING_LEVELS = ['low', 'medium', 'high', 'xhigh'] as const;
export { DEEPSEEK_BASE_URL };

type ProviderDefinition = { id: ProviderCategory; section: ProviderSection; labelKey: MessageKey; label?: string; icon: string; openAi: boolean };
type ProviderRow = { source?: ProviderEntrySource; category?: ProviderCategory; section: ProviderSection; index: number; record: Record<string, unknown>; name: string; apiKey: string; apiKeys: string[]; baseUrl: string; models: ModelOption[]; disabled: boolean; priority: number | null; authIndex: string; remark: string };
type DecoratedProviderRow = ProviderRow & { remarkIdentity: string; searchBase: string };
type ProviderSaveResult = { saved: true } | { saved: false; error: string; target: 'form' | 'models' };

export type ProviderDraft = {
  weight?: string; templateFields?: Record<string, unknown>; groupKeys?: ProviderKeyDraft[];
  name: string; apiKey: string; remark: string; baseUrl: string;
  proxyUrl?: string; proxyUrlEdited?: boolean; proxyUrlMixed?: boolean;
  priority: string; models: ModelOption[]; modelSelectionCatalog?: ModelOption[];
  prefix?: string; headersText?: string; excludedModelsText?: string; disableCooling?: boolean | null;
  websockets?: boolean; thinkingLevels?: string[]; thinkingLevelsEdited?: boolean; disabled?: boolean;
  cloakMode?: string; cloakStrictMode?: boolean; cloakSensitiveWordsText?: string; cloakCacheUserId?: boolean | null;
};
export type ProviderRecordIdentity = Pick<ProviderRow, 'section' | 'index' | 'name' | 'apiKey' | 'baseUrl'> & Partial<Pick<ProviderRow, 'record'>>;

const hasOwn = (obj: object, key: string) => Object.prototype.hasOwnProperty.call(obj, key);
const requestErrorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));
const dedupeCaseInsensitive = (items: string[]): string[] => {
  const seen = new Set<string>();
  return items.filter((item) => { const k = item.toLowerCase(); if (!item || seen.has(k)) return false; seen.add(k); return true; });
};

const setOrDel = (obj: Record<string, unknown>, key: string, value: unknown, keep: unknown = value) => { if (keep) obj[key] = value; else delete obj[key]; };
const providerDefinitions: ProviderDefinition[] = ([
  ['codex-api-key', 'codex-api-key', 'apiAccess.provider.codex', codexIcon],
  ['openai-compatibility', 'openai-compatibility', 'aliases.source.openAiCompatible', openaiIcon, true],
  ['zai', 'openai-compatibility', 'apiAccess.provider.zai', zaiIcon, true],
  ['deepseek', 'codex-api-key', 'apiAccess.provider.deepseek', deepseekIcon],
  ['claude-api-key', 'claude-api-key', 'apiAccess.provider.claude', claudeIcon],
  ['gemini-api-key', 'gemini-api-key', 'apiAccess.provider.gemini', geminiIcon],
  ['interactions-api-key', 'interactions-api-key', 'apiAccess.provider.gemini', geminiIcon, false, 'Gemini Interactions'],
  ['vertex-api-key', 'vertex-api-key', 'apiAccess.provider.gemini', vertexIcon, false, 'Vertex AI'],
  ['xai-api-key', 'xai-api-key', 'apiAccess.provider.codex', grokIcon, false, 'xAI'],
  ['meta-api-key', 'meta-api-key', 'apiAccess.provider.codex', metaIcon, false, 'Meta'],
] as ReadonlyArray<[ProviderCategory, ProviderSection, MessageKey, string, boolean?, string?]>).map(([id, section, labelKey, icon, openAi = false, label]) => ({ id, section, labelKey, icon, openAi, label }));

const DEF_BY_ID = new Map(providerDefinitions.map((d) => [d.id, d]));
const definitionFor = (category: ProviderCategory) => DEF_BY_ID.get(category) ?? providerDefinitions[0];
const providerLabel = (def: ProviderDefinition) => def.label ?? translate(getCurrentLocale(), def.labelKey);
export const providerSectionOrder = providerDefinitions.map((d) => d.id);
const providerLoadDefinitions = providerDefinitions.filter((d, i, arr) => arr.findIndex((x) => x.section === d.section) === i);
const SELECTED_CATEGORY_KEY = 'cpa-gui.api-access-selected-category.v1';

const readSelectedCategory = (): ProviderCategory => {
  const fallback = providerDefinitions[0].id;
  if (typeof window === 'undefined') return fallback;
  try { const saved = window.localStorage.getItem(SELECTED_CATEGORY_KEY) as ProviderCategory | null; return saved && DEF_BY_ID.has(saved) ? saved : fallback; } catch { return fallback; }
};
const writeSelectedCategory = (category: ProviderCategory) => { try { window.localStorage.setItem(SELECTED_CATEGORY_KEY, category); } catch {} };

const emptyRecords = (): Record<ProviderSection, Record<string, unknown>[]> => ({
  'gemini-api-key': [], 'interactions-api-key': [], 'vertex-api-key': [], 'xai-api-key': [],
  'meta-api-key': [], 'codex-api-key': [], 'claude-api-key': [], 'openai-compatibility': [],
});

const isDeepSeekRecord = (record: Record<string, unknown>) =>
  readString(record, 'name').trim().toLowerCase().includes('deepseek') || /^https?:\/\/api\.deepseek\.com(?:\/|$)/i.test(readString(record, 'base-url', 'baseUrl').trim());

export const providerCategoryMatchesRecord = (category: ProviderCategory, record: Record<string, unknown>, section: ProviderSection = definitionFor(category).section) =>
  category === 'deepseek' ? section === 'codex-api-key' && isDeepSeekRecord(record)
    : category === 'codex-api-key' ? section === 'codex-api-key' && !isDeepSeekRecord(record)
    : category === 'zai' ? section === 'openai-compatibility' && isZaiCodingPlanRecord(record)
    : category === 'openai-compatibility' ? section === 'openai-compatibility' && !isZaiCodingPlanRecord(record)
    : true;

export const sectionRecordsFromConfig = (payload: unknown, section: ProviderSection) =>
  isRecord(payload) && Array.isArray(payload[section]) ? payload[section].filter(isRecord) : [];

export const providerDragId = (row: Pick<ProviderRow, 'section' | 'index' | 'name' | 'apiKey' | 'baseUrl'>) => {
  const identity = `${row.section}\u0000${row.name}\u0000${row.apiKey}\u0000${row.baseUrl}`;
  let hash = 2166136261;
  for (let i = 0; i < identity.length; i += 1) hash = Math.imul(hash ^ identity.charCodeAt(i), 16777619);
  return `${row.section}:${(hash >>> 0).toString(36)}:${row.index}`;
};

const rowFromRecord = (section: ProviderSection, record: Record<string, unknown>, index: number): ProviderRow => {
  const grouped = Array.isArray(record.keys);
  const def = definitionFor(section);
  const entries = grouped ? providerGroupKeys(record) : def.openAi && Array.isArray(record['api-key-entries']) ? record['api-key-entries'].filter(isRecord) : [];
  const entry = entries[0] ?? null;
  const apiKeys = entries.map((item) => readString(item, 'api-key', 'apiKey')).filter(Boolean);
  const singleKey = readString(record, 'api-key', 'apiKey');
  return {
    section, index, record,
    name: grouped || def.openAi ? readString(record, 'name') || translate(getCurrentLocale(), 'apiAccess.compatibleName', { number: index + 1 }) : providerLabel(def),
    apiKey: entry ? readString(entry, 'api-key', 'apiKey') : singleKey,
    apiKeys: entry ? apiKeys : singleKey ? [singleKey] : [],
    baseUrl: readString(record, 'base-url', 'baseUrl'),
    models: Array.isArray(record.models) ? record.models.flatMap((m) => modelsFromRecord([m], true)) : modelsFromRecord(record.models, true),
    disabled: grouped ? providerGroupStatus(record) === 'disabled' : providerKeyIsDisabled(record, record),
    priority: record.priority == null ? null : readNumber(record, 'priority'),
    authIndex: entry ? readString(entry, 'auth-index', 'authIndex') : readString(record, 'auth-index', 'authIndex'),
    remark: '',
  };
};

export const providerRowsFromGroups = (section: ProviderSection, groups: Record<string, unknown>[]): ProviderRow[] =>
  providerEntries(section, groups).map(({ record, source }, index) => {
    const deepSeek = section === 'codex-api-key' && (isDeepSeekRecord(record) || isDeepSeekRecord(source.group));
    const zai = section === 'openai-compatibility' && (isZaiCodingPlanRecord(record) || isZaiCodingPlanRecord(source.group));
    const row = rowFromRecord(section, record, index);
    const key = source.keyIndex !== undefined && Array.isArray(source.group.keys) ? source.group.keys[source.keyIndex] : undefined;
    return { ...row, source, category: deepSeek ? 'deepseek' : zai ? 'zai' : section, name: deepSeek ? 'DeepSeek' : row.name, disabled: isRecord(key) ? providerKeyIsDisabled(source.group, key) : row.disabled };
  });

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

const providerConfigIdentity = (record: Record<string, unknown>) => {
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
  const row = rowFromRecord(section, record, 0);
  return { providerName: readString(record, 'name'), baseUrl: row.baseUrl, apiKeys: row.apiKeys, configIdentity: providerRemarkConfigIdentity(record) };
};
const apiAccessRemarkLocatorFromRow = (row: ProviderRow): ApiAccessRemarkLocator => ({
  providerName: readString(row.record, 'name'), baseUrl: row.baseUrl, apiKeys: row.apiKeys, configIdentity: providerRemarkConfigIdentity(row.record),
});
const providerHealthIdentity = (row: ProviderRow) =>
  [row.section, row.index, row.name, row.baseUrl, row.authIndex, row.apiKeys.join('\u0000'), row.models.map((m) => m.name).join('\u0000')].join('\u0001');

const MODEL_PROVIDER_BY_SECTION: Record<ProviderSection, ModelProvider> = {
  'gemini-api-key': 'gemini', 'interactions-api-key': 'interactions', 'vertex-api-key': 'vertex', 'xai-api-key': 'xai',
  'meta-api-key': 'meta', 'claude-api-key': 'claude', 'codex-api-key': 'codex', 'openai-compatibility': 'openai',
};
const providerModelType = (section: ProviderSection, record?: Record<string, unknown>): ModelProvider =>
  section === 'codex-api-key' && record && isDeepSeekRecord(record) ? 'deepseek' : MODEL_PROVIDER_BY_SECTION[section];
const providerHeadersFromRecord = (record: Record<string, unknown>) =>
  isRecord(record.headers) ? Object.fromEntries(Object.entries(record.headers).map(([k, v]) => [k, String(v)])) : {};

export const hasDuplicateProviderRecord = (section: ProviderSection, records: Record<string, unknown>[], candidates: Record<string, unknown>[], targetIndex = -1) => {
  const openAi = definitionFor(section).openAi;
  const candidateMeta = candidates.map((c) => ({
    grouped: Array.isArray(c.keys), name: readString(c, 'name'), key: readString(c, 'api-key', 'apiKey'), base: readString(c, 'base-url', 'baseUrl'),
    identity: !Array.isArray(c.keys) && !openAi && section !== 'gemini-api-key' ? (() => { const { name: _n, ...rest } = c; return providerConfigIdentity(rest); })() : '',
  }));
  return records.some((record, index) => {
    if (index === targetIndex) return false;
    let recordIdentity: string | null = null;
    return candidateMeta.some((c) => {
      if (c.grouped || openAi) return readString(record, 'name') === c.name;
      if (section === 'gemini-api-key') return readString(record, 'api-key', 'apiKey') === c.key && readString(record, 'base-url', 'baseUrl') === c.base;
      if (recordIdentity === null) { const { name: _n, ...rest } = record; recordIdentity = providerConfigIdentity(rest); }
      return recordIdentity === c.identity;
    });
  });
};

// O(N) model matching via keyed queues.
const mergeModelRecords = (current: unknown, selected: ModelOption[]) => {
  const existing = Array.isArray(current) ? current : [];
  const byNameAlias = new Map<string, number[]>();
  const byName = new Map<string, number[]>();
  const pushMap = (map: Map<string, number[]>, k: string, i: number) => { const q = map.get(k); if (q) q.push(i); else map.set(k, [i]); };
  existing.forEach((item, idx) => {
    if (!isRecord(item)) return;
    const n = readString(item, 'name').toLowerCase();
    pushMap(byNameAlias, `${n}\0${readString(item, 'alias').toLowerCase()}`, idx);
    pushMap(byName, n, idx);
  });
  const takeFrom = (q: number[] | undefined, consumed: Set<number>): number => { while (q?.length) { const i = q.shift()!; if (!consumed.has(i)) return i; } return -1; };
  const consumed = new Set<number>(), selectedNames = new Set<string>(), seen = new Set<string>();
  const models: Record<string, unknown>[] = [];
  for (const model of selected) {
    const name = model.name.trim(), key = name.toLowerCase();
    if (!name || seen.has(key)) continue;
    seen.add(key); selectedNames.add(key);
    const requested = (model.alias ?? '').trim();
    let matchedIndex = takeFrom(byNameAlias.get(`${key}\0${requested.toLowerCase()}`), consumed);
    if (matchedIndex < 0) matchedIndex = takeFrom(byName.get(key), consumed);
    if (matchedIndex >= 0) consumed.add(matchedIndex);
    const matched = matchedIndex >= 0 ? existing[matchedIndex] : undefined;
    const next: Record<string, unknown> = model.config ? { ...model.config } : isRecord(matched) ? { ...matched } : {};
    next.name = name;
    const storedAlias = readString(next, 'alias'), alias = usableModelAlias(requested);
    if (alias && alias !== name) next.alias = alias;
    else if (requested && storedAlias && requested.toLowerCase() === storedAlias.toLowerCase() && requested.toLowerCase() !== key) next.alias = storedAlias;
    else if (requested && requested !== name) throw new Error(translate(getCurrentLocale(), 'aliases.error.invalidAlias'));
    else delete next.alias;
    if (model.thinking) next.thinking = { ...model.thinking };
    models.push(next);
  }
  existing.forEach((item, idx) => { if (!consumed.has(idx) && isRecord(item) && selectedNames.has(readString(item, 'name').toLowerCase())) models.push({ ...item }); });
  return models;
};

export const exclusionsForModelSelection = (currentText: string, discoveredModels: ModelOption[], selectedModels: ModelOption[]) => {
  const discovered = new Map<string, string>();
  for (const m of discoveredModels) { const n = m.name.trim(); if (n && !discovered.has(n.toLowerCase())) discovered.set(n.toLowerCase(), n); }
  const selected = new Set(selectedModels.map((m) => m.name.trim().toLowerCase()).filter(Boolean));
  const selectedClient = new Set(selectedModels.filter((m) => m.name.trim()).map((m) => (m.alias?.trim() || m.name.trim()).toLowerCase()));
  const next = currentText.split(/[,\n]/).map((v) => v.trim()).filter((r) => r && !discovered.has(r.toLowerCase()));
  if (selected.size > 0) discovered.forEach((name, key) => { if (!selected.has(key) && !selectedClient.has(key)) next.push(name); });
  return dedupeCaseInsensitive(next).join('\n');
};

export const modelSelectionForDiscovery = (configuredModels: ModelOption[], discoveredModels: ModelOption[], excludedModelsText: string) => {
  const configured = new Set(configuredModels.map((m) => m.name.trim().toLowerCase()).filter(Boolean));
  if (configured.size > 0) return configured;
  const excludedRules = excludedModelsText.split(/[,\n]/).map((r) => r.trim()).filter(Boolean);
  return new Set(discoveredModels.filter((m) => !excludedRules.some((r) => modelMatchesRule(m.name, r))).map((m) => m.name.toLowerCase()));
};

export const parseProviderApiKeys = (value: string) => {
  const seen = new Set<string>();
  return value.split(/\r?\n/).map((s) => s.trim()).filter((s) => { if (!s || seen.has(s)) return false; seen.add(s); return true; });
};

const mergeOpenAiApiKeyEntries = (current: unknown, apiKey: string) => {
  const entries = Array.isArray(current) ? current.filter(isRecord) : [];
  const byKey = new Map<string, number[]>();
  entries.forEach((e, i) => { const k = readString(e, 'api-key', 'apiKey'); const q = byKey.get(k); if (q) q.push(i); else byKey.set(k, [i]); });
  const used = new Set<number>();
  return parseProviderApiKeys(apiKey).map((key, idx) => {
    let matched = -1;
    const q = byKey.get(key);
    while (q?.length) { const i = q.shift()!; if (!used.has(i)) { matched = i; break; } }
    if (matched < 0 && entries[idx] && !used.has(idx)) matched = idx;
    if (matched >= 0) used.add(matched);
    const next = matched >= 0 ? stripResponseFields(entries[matched]) : {};
    next['api-key'] = key;
    return next;
  });
};

const thinkingLevelsFromModels = (models: ModelOption[]): string[] =>
  dedupeCaseInsensitive(models.flatMap((m) => (Array.isArray(m.thinking?.levels) ? m.thinking.levels.map((l) => String(l).trim().toLowerCase()).filter(Boolean) : [])));

const applyThinkingLevelsToModels = (models: Record<string, unknown>[], levels: string[] | undefined) => {
  for (const model of models) {
    const thinking = isRecord(model.thinking) ? { ...model.thinking } : {};
    if (levels?.length) thinking.levels = [...levels]; else delete thinking.levels;
    if (Object.keys(thinking).length) model.thinking = thinking; else delete model.thinking;
  }
};

export const providerProxyDraftFromRecord = (section: ProviderSection, record: Record<string, unknown>): Pick<ProviderDraft, 'proxyUrl' | 'proxyUrlEdited' | 'proxyUrlMixed'> => {
  if (Array.isArray(record.keys)) return { proxyUrl: readString(record, 'proxy-url'), proxyUrlEdited: false, proxyUrlMixed: false };
  const openAi = definitionFor(section).openAi;
  const entries = openAi && Array.isArray(record['api-key-entries']) ? record['api-key-entries'].filter(isRecord) : [];
  const firstProxy = readString(entries[0], 'proxy-url', 'proxyUrl');
  const proxyUrlMixed = entries.some((e) => readString(e, 'proxy-url', 'proxyUrl') !== firstProxy);
  return { proxyUrl: openAi ? (proxyUrlMixed ? '' : firstProxy) : readString(record, 'proxy-url', 'proxyUrl'), proxyUrlEdited: false, proxyUrlMixed };
};

const TEMPLATE_KEYS = ['request-retry', 'request-scoped-errors', 'support-prompt-cache-key', 'disable-codex-cloaking', 'alpha-search', 'rebuild-mid-system-message', 'fingerprint-profile', 'experimental-cch-signing'] as const;

const draftFromRow = (row: ProviderRow): ProviderDraft => {
  const def = definitionFor(row.section);
  const isDeepSeek = row.category === 'deepseek' || (row.section === 'codex-api-key' && isDeepSeekRecord(row.record));
  const cloak = isRecord(row.record.cloak) ? row.record.cloak : null;
  return {
    weight: row.record.weight == null ? '' : String(row.record.weight),
    templateFields: Object.fromEntries(TEMPLATE_KEYS.filter((f) => hasOwn(row.record, f)).map((f) => [f, structuredClone(row.record[f])])),
    ...(Array.isArray(row.record.keys) ? { groupKeys: providerGroupKeys(row.record).map(providerKeyDraft) } : {}),
    name: Array.isArray(row.record.keys) ? row.name : isDeepSeek ? 'DeepSeek' : row.name,
    apiKey: def.openAi ? row.apiKeys.join('\n') : row.apiKey,
    remark: row.remark || (!Array.isArray(row.record.keys) && def.openAi && !isDeepSeek ? row.name : ''),
    baseUrl: row.baseUrl,
    ...providerProxyDraftFromRecord(row.section, row.record),
    priority: row.priority === null ? '' : String(row.priority),
    models: row.models,
    prefix: readString(row.record, 'prefix'),
    headersText: isRecord(row.record.headers) ? Object.entries(row.record.headers).map(([k, v]) => `${k}: ${String(v)}`).join('\n') : '',
    excludedModelsText: Array.isArray(row.record['excluded-models']) ? row.record['excluded-models'].map(String).filter((m) => m.trim() !== '*').join('\n') : '',
    disableCooling: typeof row.record['disable-cooling'] === 'boolean' ? row.record['disable-cooling'] : null,
    websockets: readBoolean(row.record, 'websockets'),
    thinkingLevels: def.openAi ? thinkingLevelsFromModels(row.models) : undefined,
    thinkingLevelsEdited: false,
    disabled: row.disabled,
    cloakMode: cloak ? readString(cloak, 'mode') : '',
    cloakStrictMode: cloak ? readBoolean(cloak, 'strict-mode', 'strictMode') : false,
    cloakSensitiveWordsText: cloak && Array.isArray(cloak['sensitive-words']) ? cloak['sensitive-words'].map(String).join('\n') : '',
    cloakCacheUserId: cloak && typeof cloak['cache-user-id'] === 'boolean' ? cloak['cache-user-id'] : null,
  };
};

export const providerDraftFromRecord = (section: ProviderSection, record: Record<string, unknown>) => draftFromRow(rowFromRecord(section, record, 0));

const emptyProviderDraft = (): ProviderDraft => ({
  templateFields: {}, name: '', apiKey: '', remark: '', baseUrl: '', proxyUrl: '', priority: '', models: [],
  prefix: '', headersText: '', excludedModelsText: '', disableCooling: null, websockets: false, disabled: false,
  cloakMode: '', cloakStrictMode: false, cloakSensitiveWordsText: '', cloakCacheUserId: null,
});

export const createProviderDraft = (category: ProviderCategory): ProviderDraft => {
  const draft = emptyProviderDraft();
  if (category === 'openai-compatibility' || category === 'zai') return { ...draft, ...(category === 'zai' ? { name: 'z.ai', baseUrl: ZAI_CODING_PLAN_BASE_URL } : {}), thinkingLevels: [], thinkingLevelsEdited: false };
  return category === 'deepseek' ? { ...draft, name: 'DeepSeek', remark: '', baseUrl: DEEPSEEK_BASE_URL } : draft;
};

export const applyProviderRemarkIdentity = (category: ProviderCategory, draft: ProviderDraft): ProviderDraft =>
  draft.groupKeys ? draft
    : category === 'deepseek' ? { ...draft, name: draft.name.trim() || 'DeepSeek' }
    : category === 'zai' ? { ...draft, name: draft.name.trim() || 'z.ai', baseUrl: draft.baseUrl.trim() || ZAI_CODING_PLAN_BASE_URL }
    : definitionFor(category).openAi ? { ...draft, name: draft.remark.trim() } : draft;

export const applyProviderPreset = (category: ProviderCategory, draft: ProviderDraft): ProviderDraft => {
  if (!definitionFor(category).openAi || draft.thinkingLevels === undefined || draft.thinkingLevelsEdited === false) return draft;
  const levels = draft.thinkingLevels;
  return {
    ...draft,
    models: draft.models.map((model) => {
      const thinking = { ...model.thinking };
      if (levels.length > 0) thinking.levels = [...levels]; else delete thinking.levels;
      const { thinking: _t, ...rest } = model;
      return Object.keys(thinking).length > 0 ? { ...rest, thinking } : rest;
    }),
  };
};

export const parseProviderHeaders = (value: string): Record<string, string> => {
  const headers: Record<string, string> = {};
  const lowerToKey = new Map<string, string>();
  value.split(/\r?\n/).forEach((line, index) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    const sep = trimmed.indexOf(':');
    if (sep <= 0) throw new Error(translate(getCurrentLocale(), 'apiAccess.error.headerMissingColon', { number: index + 1 }));
    const [key, val] = [trimmed.slice(0, sep).trim(), trimmed.slice(sep + 1).trim()];
    if (!/^[A-Za-z0-9!#$%&'*+.^_`|~-]+$/.test(key) || !val) throw new Error(translate(getCurrentLocale(), 'apiAccess.error.headerInvalid', { number: index + 1 }));
    const dup = lowerToKey.get(key.toLowerCase());
    if (dup) delete headers[dup];
    lowerToKey.set(key.toLowerCase(), key);
    headers[key] = val;
  });
  return headers;
};

const applyAdvancedFields = (next: Record<string, unknown>, section: ProviderSection, draft: ProviderDraft) => {
  if (draft.prefix !== undefined) setOrDel(next, 'prefix', draft.prefix.trim());
  if (draft.headersText !== undefined) { const h = parseProviderHeaders(draft.headersText); setOrDel(next, 'headers', h, Object.keys(h).length); }
  if (draft.excludedModelsText !== undefined && section !== 'openai-compatibility') {
    const excludedText = draft.modelSelectionCatalog && draft.models.some((m) => m.name.trim())
      ? exclusionsForModelSelection(draft.excludedModelsText, draft.modelSelectionCatalog, (Array.isArray(next.models) ? next.models : []).filter(isRecord).map((m) => ({ name: readString(m, 'name'), alias: readString(m, 'alias') })))
      : draft.excludedModelsText;
    const excluded = dedupeCaseInsensitive(excludedText.split(/[,\n]/).map((v) => v.trim()).filter(Boolean));
    if (draft.disabled && !excluded.includes('*')) excluded.push('*');
    setOrDel(next, 'excluded-models', excluded, excluded.length);
  }
  if (draft.disableCooling !== undefined) setOrDel(next, 'disable-cooling', draft.disableCooling, draft.disableCooling !== null);
  if (draft.websockets !== undefined && (section === 'codex-api-key' || section === 'xai-api-key')) next.websockets = draft.websockets;
  if (section === 'claude-api-key' && (draft.cloakMode !== undefined || draft.cloakStrictMode !== undefined || draft.cloakSensitiveWordsText !== undefined || draft.cloakCacheUserId !== undefined)) {
    const cloak: Record<string, unknown> = isRecord(next.cloak) ? { ...next.cloak } : {};
    if (draft.cloakMode !== undefined) setOrDel(cloak, 'mode', draft.cloakMode.trim());
    if (draft.cloakStrictMode !== undefined) { delete cloak.strictMode; setOrDel(cloak, 'strict-mode', true, draft.cloakStrictMode); }
    if (draft.cloakSensitiveWordsText !== undefined) { delete cloak.sensitiveWords; const w = [...new Set(draft.cloakSensitiveWordsText.split(/[,\n]/).map((v) => v.trim()).filter(Boolean))]; setOrDel(cloak, 'sensitive-words', w, w.length); }
    if (draft.cloakCacheUserId !== undefined) { delete cloak.cacheUserId; setOrDel(cloak, 'cache-user-id', draft.cloakCacheUserId, draft.cloakCacheUserId !== null); }
    setOrDel(next, 'cloak', cloak, Object.keys(cloak).length);
  }
  return next;
};

export const buildProviderRecord = (section: ProviderSection, draft: ProviderDraft, current?: Record<string, unknown>) => {
  const record = current ? stripResponseFields(current) : {};
  const priority = draft.priority.trim() ? Number(draft.priority.trim()) : null;
  if (priority !== null && !Number.isSafeInteger(priority)) throw new Error(translate(getCurrentLocale(), 'apiAccess.error.priorityInteger'));
  const models = mergeModelRecords(record.models, draft.models);
  const next: Record<string, unknown> = definitionFor(section).openAi
    ? (() => {
      if (draft.thinkingLevels !== undefined && draft.thinkingLevelsEdited !== false) applyThinkingLevelsToModels(models, draft.thinkingLevels);
      const entries = mergeOpenAiApiKeyEntries(record['api-key-entries'], draft.apiKey.trim());
      if (draft.proxyUrlEdited !== false && draft.proxyUrl !== undefined) { const p = draft.proxyUrl.trim(); entries.forEach((e) => setOrDel(e, 'proxy-url', p)); }
      return { ...record, name: draft.name.trim(), 'base-url': draft.baseUrl.trim(), 'api-key-entries': entries, models };
    })()
    : (() => {
      const out: Record<string, unknown> = { ...record, 'api-key': draft.apiKey.trim(), models };
      if (section === 'codex-api-key' && draft.name.trim().toLowerCase() === 'deepseek') out.name = 'DeepSeek';
      setOrDel(out, 'base-url', draft.baseUrl.trim());
      if (draft.proxyUrl !== undefined && draft.proxyUrlEdited !== false) setOrDel(out, 'proxy-url', draft.proxyUrl.trim());
      return out;
    })();
  setOrDel(next, 'priority', priority, priority !== null && Number.isFinite(priority));
  return applyAdvancedFields(next, section, draft);
};

function preserveUnchangedFields(next: Record<string, unknown>, current: Record<string, unknown> | undefined, draft: ProviderDraft, baseline: ProviderDraft, fields: readonly [keyof ProviderDraft, string][], skipField?: (field: keyof ProviderDraft) => boolean) {
  for (const [field, configField] of fields) {
    if (skipField?.(field) || !deepEqual(draft[field], baseline[field])) continue;
    if (current && hasOwn(current, configField)) next[configField] = structuredClone(current[configField]); else delete next[configField];
  }
}

export const buildProviderKeyRecord = (section: ProviderSection, draft: ProviderDraft, current?: Record<string, unknown>): Record<string, unknown> => {
  const next = buildProviderRecord(section, draft, current);
  if (current && hasOwn(current, 'name')) next.name = current.name; else delete next.name;
  const baseline = current ? providerDraftFromRecord(section, current) : emptyProviderDraft();
  if (!deepEqual(draft.models, baseline.models)) next.models = draft.models.filter((m) => m.name.trim()).flatMap((m) => mergeModelRecords([], [m]));
  preserveUnchangedFields(next, current, draft, baseline, [['apiKey', 'api-key'], ['baseUrl', 'base-url'], ['proxyUrl', 'proxy-url'], ['priority', 'priority'], ['prefix', 'prefix'], ['headersText', 'headers'], ['excludedModelsText', 'excluded-models'], ['disableCooling', 'disable-cooling'], ['websockets', 'websockets'], ['models', 'models']], (f) => f === 'excludedModelsText' && Boolean(draft.modelSelectionCatalog));
  const cloakPairs: readonly [keyof ProviderDraft, string][] = [['cloakMode', 'mode'], ['cloakStrictMode', 'strict-mode'], ['cloakSensitiveWordsText', 'sensitive-words'], ['cloakCacheUserId', 'cache-user-id']];
  if (cloakPairs.every(([f]) => deepEqual(draft[f], baseline[f]))) {
    if (current && hasOwn(current, 'cloak')) next.cloak = structuredClone(current.cloak); else delete next.cloak;
  } else if (isRecord(current?.cloak)) {
    const cloak = isRecord(next.cloak) ? { ...next.cloak } : {};
    preserveUnchangedFields(cloak, current.cloak, draft, baseline, cloakPairs);
    if (Object.keys(cloak).length) next.cloak = cloak; else delete next.cloak;
  }
  const weight = draft.weight?.trim() ?? '';
  if (weight && (!Number.isSafeInteger(Number(weight)) || Number(weight) > 1_000_000)) throw new Error(translate(getCurrentLocale(), 'apiAccess.groups.invalidKey', { field: 'weight' }));
  if (weight !== (baseline.weight?.trim() ?? '')) { if (weight) next.weight = Number(weight); else delete next.weight; }
  for (const field of new Set([...Object.keys(baseline.templateFields ?? {}), ...Object.keys(draft.templateFields ?? {})])) {
    if (deepEqual(baseline.templateFields?.[field], draft.templateFields?.[field])) continue;
    if (hasOwn(draft.templateFields ?? {}, field)) next[field] = structuredClone(draft.templateFields![field]); else delete next[field];
  }
  const invalid = validateProviderTemplateRecord(next);
  if (invalid) throw new Error(translate(getCurrentLocale(), 'apiAccess.groups.invalidKey', { field: invalid }));
  return next;
};

export const providerDraftConnection = (draft: Pick<ProviderDraft, 'headersText' | 'proxyUrl'>, key?: ProviderKeyDraft) =>
  effectiveProviderKey({ headers: parseProviderHeaders(draft.headersText ?? ''), 'proxy-url': draft.proxyUrl }, key ? serializeProviderKey(key) : {});

export const buildProviderGroupRecord = (section: ProviderSection, draft: ProviderDraft, current?: Record<string, unknown>): Record<string, unknown> => {
  const sharedDraft: ProviderDraft = { ...draft, apiKey: '', proxyUrlEdited: true, websockets: undefined, cloakMode: undefined, cloakStrictMode: undefined, cloakSensitiveWordsText: undefined, cloakCacheUserId: undefined, disabled: Array.isArray(current?.['excluded-models']) && current['excluded-models'].includes('*') };
  const next = buildProviderRecord(section, sharedDraft, current);
  const existing = Array.isArray(current?.models) ? current.models : [];
  const used = new Set<number>();
  next.models = draft.models.filter((m) => m.name.trim()).flatMap((model) => {
    let idx = existing.findIndex((it, i) => !used.has(i) && isRecord(it) && readString(it, 'name') === model.name && readString(it, 'alias') === (model.alias ?? ''));
    if (idx < 0) idx = existing.findIndex((it, i) => !used.has(i) && isRecord(it) && readString(it, 'name') === model.name);
    if (idx >= 0) used.add(idx);
    return mergeModelRecords(idx >= 0 ? [existing[idx]] : [], [model]);
  });
  if (section === 'openai-compatibility' && draft.thinkingLevelsEdited) applyThinkingLevelsToModels(next.models as Record<string, unknown>[], draft.thinkingLevels);
  applyAdvancedFields(next, section, sharedDraft);
  delete next['api-key']; delete next['api-key-entries'];
  next.name = draft.name.trim();
  if (draft.proxyUrl?.trim()) next['proxy-url'] = draft.proxyUrl.trim(); else delete next['proxy-url'];
  next.keys = (draft.groupKeys ?? []).map(serializeProviderKey);
  if (draft.templateFields) {
    for (const f of ['request-retry', 'request-scoped-errors', 'support-prompt-cache-key']) {
      if (hasOwn(draft.templateFields, f)) next[f] = structuredClone(draft.templateFields[f]); else delete next[f];
    }
  }
  if (current) {
    preserveUnchangedFields(next, current, draft, draftFromRow(rowFromRecord(section, current, 0)), [['baseUrl', 'base-url'], ['proxyUrl', 'proxy-url'], ['priority', 'priority'], ['prefix', 'prefix'], ['headersText', 'headers'], ['excludedModelsText', 'excluded-models'], ['disableCooling', 'disable-cooling'], ['models', 'models']], (f) => (f === 'models' && Boolean(draft.thinkingLevelsEdited)) || (f === 'excludedModelsText' && Boolean(draft.modelSelectionCatalog)));
  }
  const invalid = validateProviderTemplateRecord(next);
  if (invalid) throw new Error(`${providerText('invalid')}${invalid}`);
  return next;
};

const providerPrimaryIdentityMatches = (row: ProviderRecordIdentity, record: Record<string, unknown>) =>
  Array.isArray(record.keys) || definitionFor(row.section).openAi ? readString(record, 'name') === row.name : readString(record, 'api-key', 'apiKey') === row.apiKey;

export const resolveProviderRecordIndex = (records: Record<string, unknown>[], row: ProviderRecordIdentity) => {
  if (row.record) {
    const identity = providerConfigIdentity(row.record);
    const matches = records.flatMap((r, i) => (providerConfigIdentity(r) === identity ? [i] : []));
    if (matches.length === 1) return matches[0];
    if (matches.length > 1) return matches.includes(row.index) ? row.index : -1;
    const withoutBaseUrl = (r: Record<string, unknown>) => { const { 'base-url': _a, baseUrl: _b, ...rest } = r; return providerConfigIdentity(rest); };
    const rowNoBase = withoutBaseUrl(row.record);
    const defaultUrlMatches = records.flatMap((r, i) => (providerPrimaryIdentityMatches(row, r) && (!readString(r, 'base-url', 'baseUrl') || !row.baseUrl) && withoutBaseUrl(r) === rowNoBase ? [i] : []));
    return defaultUrlMatches.length === 1 ? defaultUrlMatches[0] : -1;
  }
  const exactMatches = records.flatMap((r, i) => ((Array.isArray(r.keys) || definitionFor(row.section).openAi ? readString(r, 'name') === row.name : readString(r, 'api-key', 'apiKey') === row.apiKey && readString(r, 'base-url', 'baseUrl') === row.baseUrl) ? [i] : []));
  if (exactMatches.length === 1) return exactMatches[0];
  if (exactMatches.length > 1) return -1;
  if (records[row.index] && providerPrimaryIdentityMatches(row, records[row.index])) return row.index;
  const primary = records.flatMap((r, i) => (providerPrimaryIdentityMatches(row, r) ? [i] : []));
  return primary.length === 1 ? primary[0] : -1;
};

export const reorderProviderRecords = (records: Record<string, unknown>[], scopeRows: ProviderRecordIdentity[], source: ProviderRecordIdentity, target: ProviderRecordIdentity) => {
  const [sourceIndex, targetIndex] = [resolveProviderRecordIndex(records, source), resolveProviderRecordIndex(records, target)];
  if (sourceIndex < 0 || targetIndex < 0 || sourceIndex === targetIndex) return null;
  const scopedIndexes = [...new Set(scopeRows.map((r) => resolveProviderRecordIndex(records, r)).filter((i) => i >= 0))].sort((a, b) => a - b);
  const [srcPos, dstPos] = [scopedIndexes.indexOf(sourceIndex), scopedIndexes.indexOf(targetIndex)];
  if (srcPos < 0 || dstPos < 0) return null;
  const reordered = scopedIndexes.map((i) => stripResponseFields(records[i]));
  reordered.splice(dstPos, 0, ...reordered.splice(srcPos, 1));
  const next = records.map(stripResponseFields);
  scopedIndexes.forEach((recordIndex, pos) => { next[recordIndex] = reordered[pos]; });
  return next;
};

export const isModelExcluded = (record: Record<string, unknown>, modelName: string) => {
  const normalized = modelName.trim().toLowerCase();
  return Array.isArray(record['excluded-models']) && record['excluded-models'].some((rule) => {
    const val = String(rule).trim();
    return val === '*' || modelMatchesRule(modelName, val) || val.toLowerCase() === normalized;
  });
};

export const providerSupportsModelExclusions = (section: ProviderSection) => !definitionFor(section).openAi;

export const providerRecordWithModelEnabledState = (section: ProviderSection, record: Record<string, unknown>, modelName: string, enabled: boolean) => {
  if (!providerSupportsModelExclusions(section)) return null;
  const normalized = modelName.trim().toLowerCase();
  const next = stripResponseFields(record);
  if (!normalized) return next;
  const excluded = (Array.isArray(next['excluded-models']) ? next['excluded-models'].map(String).filter((m) => m.trim()) : []).filter((m) => m.trim().toLowerCase() !== normalized);
  if (!enabled) excluded.push(modelName.trim());
  if (excluded.length) next['excluded-models'] = excluded; else delete next['excluded-models'];
  return next;
};

export const providerRecordWithDisabledState = (section: ProviderSection, record: Record<string, unknown>, disabled: boolean) => {
  const next = stripResponseFields(record);
  if (definitionFor(section).openAi) { next.disabled = disabled; return next; }
  delete next.disabled;
  const excluded = Array.isArray(next['excluded-models']) ? next['excluded-models'].map(String).filter((m) => m.trim() !== '*') : [];
  if (disabled) excluded.push('*');
  if (excluded.length) next['excluded-models'] = excluded; else delete next['excluded-models'];
  return next;
};

// ---------- UI Components ----------

function SortableProviderRow({ row, disabled, dragLabel, isDragOver, children }: { row: ProviderRow; disabled: boolean; dragLabel: string; isDragOver: boolean; children: ReactNode }) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({ id: providerDragId(row), disabled, transition: { duration: 220, easing: 'cubic-bezier(0.2, 0, 0, 1)' } });
  const style: CSSProperties = {
    position: 'relative', zIndex: isDragging ? 2 : undefined, transition: isDragging ? undefined : transition,
    transform: DndCss.Transform.toString(transform ? { ...transform, scaleX: isDragging ? 1.012 : transform.scaleX, scaleY: isDragging ? 1.012 : transform.scaleY } : transform),
  };
  return (
    <article ref={setNodeRef} style={style} className={`real-provider-row${isDragging ? ' dragging' : ''}${isDragOver && !isDragging ? ' drag-over' : ''}${row.disabled ? ' disabled' : ''}`}>
      <button type="button" className="icon-button quiet ghost small-button provider-drag-handle" disabled={disabled} aria-label={dragLabel} title={dragLabel} {...attributes} {...listeners}><GripVertical size={17} aria-hidden="true" /></button>
      {children}
    </article>
  );
}

const ProviderRowBody = memo(function ProviderRowBody({ row, busy, badge, onHealth, onToggle, onEdit, onDelete }: {
  row: ProviderRow; busy: boolean; badge?: ReactNode;
  onHealth: (r: ProviderRow) => void; onToggle: (r: ProviderRow) => void; onEdit: (r: ProviderRow) => void; onDelete: (r: ProviderRow) => void;
}) {
  const { t } = useI18n();
  const displayName = row.remark || row.name;
  return (
    <>
      <div className="provider-row-main">
        <div className="provider-row-title"><strong title={displayName}>{displayName}</strong>{badge}</div>
        <span className="provider-row-url" title={row.baseUrl || undefined}>{row.baseUrl || t('apiAccess.defaultUrl')}</span>
        <div className="provider-row-meta">
          <code title={t('apiAccess.keys.count', { count: row.apiKeys.length })}>{row.apiKeys.length > 1 ? t('apiAccess.keys.summary', { key: maskSecret(row.apiKey), count: row.apiKeys.length }) : maskSecret(row.apiKey)}</code>
          {row.models.length > 0 ? <span className="provider-row-models">{t('apiAccess.models.summary', { count: row.models.length })}</span> : null}
          {row.priority === null ? null : <span>{t('apiAccess.priorityValue', { priority: row.priority })}</span>}
        </div>
      </div>
      <div className="provider-row-actions">
        <button type="button" className="secondary-button small-button provider-health-button" onClick={() => onHealth(row)} disabled={busy}>{t('apiAccess.health.action')}</button>
        <label className="provider-enabled-control">
          <span>{t(row.disabled ? 'apiAccess.status.disabled' : 'apiAccess.status.enabled')}</span>
          <Switch checked={!row.disabled} onChange={() => onToggle(row)} disabled={busy} aria-label={t('apiAccess.toggleAria', { remark: displayName, action: row.disabled ? t('common.enable') : t('common.disable') })} />
        </label>
        <button type="button" className="icon-button quiet small-button" onClick={() => onEdit(row)} disabled={busy} title={t('common.edit')} aria-label={t('common.edit')}><Edit3 size={16} aria-hidden="true" /></button>
        <button type="button" className="icon-button danger small-button" onClick={() => onDelete(row)} disabled={busy} title={t('common.delete')} aria-label={t('common.delete')}><Trash2 size={16} aria-hidden="true" /></button>
      </div>
    </>
  );
});

export function ApiAccessPage() {
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const { t } = useI18n();
  const [records, setRecords] = useState(emptyRecords);
  const [activeCategory, setActiveCategory] = useState<ProviderCategory>(readSelectedCategory);
  const [filter, setFilter] = useState('');
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const feedback = useAppNotice();
  const { showNotice: setNotice } = feedback;
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingRow, setEditingRow] = useState<ProviderRow | null>(null);
  const [dialogCategory, setDialogCategory] = useState<ProviderCategory>(activeCategory);
  const [dialogDraft, setDialogDraft] = useState<ProviderDraft>(emptyProviderDraft);
  const [apiAccessRemarks, setApiAccessRemarks] = useState<Record<string, string>>({});
  const [healthDialogRow, setHealthDialogRow] = useState<ProviderRow | null>(null);
  const [healthDialogSession, setHealthDialogSession] = useState(0);
  const openHealthDialog = (row: ProviderRow) => { setHealthDialogSession((s) => s + 1); setHealthDialogRow(row); };
  const [dragOverId, setDragOverId] = useState<string | null>(null);
  const activeDefinition = definitionFor(activeCategory);
  const dragSensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 8 } }), useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }));

  const loadProviders = useCallback(async (showLoading = true) => {
    if (showLoading) setLoading(true);
    setError('');
    try {
      const responses = await Promise.allSettled(providerLoadDefinitions.map(async (def) => ({ section: def.section, records: await providerGroupsApi.get(def.section) })));
      const updates: Array<{ section: ProviderSection; records: Record<string, unknown>[] }> = [];
      const failures: string[] = [];
      responses.forEach((res, i) => {
        if (res.status === 'fulfilled') updates.push(res.value);
        else failures.push(`${providerLabel(providerLoadDefinitions[i])}: ${String(res.reason)}`);
      });
      if (updates.length) {
        setRecords((current) => {
          const next = { ...current };
          updates.forEach(({ section, records: recs }) => { next[section] = recs; });
          return next;
        });
      }
      if (failures.length) setError(translate(getCurrentLocale(), 'apiAccess.error.partialLoad', { errors: failures.join('; ') }));
    } catch (err) { setError(String(err)); } finally { if (showLoading) setLoading(false); }
  }, []);

  useEffect(() => { void loadProviders(); }, [loadProviders]);

  const baseRows = useMemo<DecoratedProviderRow[]>(() => providerLoadDefinitions.flatMap((def) =>
    providerRowsFromGroups(def.section, records[def.section]).map((row) => {
      const excludedText = Array.isArray(row.record['excluded-models']) ? row.record['excluded-models'].map(String).join(' ') : '';
      return {
        ...row, remarkIdentity: providerRemarkIdentity(row.section, apiAccessRemarkLocatorFromRow(row)),
        searchBase: [row.name, ...row.apiKeys, row.baseUrl, row.models.map(modelSearchText).join(' '), excludedText, providerLabel(definitionFor(row.category ?? row.section))].join(' ').toLowerCase(),
      };
    }),
  ), [records]);

  useEffect(() => {
    if (baseRows.length === 0) { setApiAccessRemarks({}); return; }
    let disposed = false;
    void resolveApiAccessRemarks({
      queries: baseRows.flatMap((row) => [
        { providerSection: row.section, ...apiAccessRemarkLocatorFromRow(row) },
        { providerSection: row.section, ...apiAccessRemarkLocatorFromRecord(row.section, row.source?.group ?? row.record) },
      ]),
    }).then((remarks) => { if (!disposed) setApiAccessRemarks(Object.fromEntries(baseRows.map((row, i) => [row.remarkIdentity, remarks[i * 2] || remarks[i * 2 + 1] || '']))); })
      .catch(() => { if (!disposed) setApiAccessRemarks({}); });
    return () => { disposed = true; };
  }, [baseRows]);

  const { rows, crossCategoryRows, categoryCounts } = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const counts = new Map<ProviderCategory, number>();
    const active: DecoratedProviderRow[] = [], cross: DecoratedProviderRow[] = [];
    for (const row of baseRows) {
      const remark = apiAccessRemarks[row.remarkIdentity] ?? '';
      const decorated = remark ? { ...row, remark } : row;
      if (q && !decorated.searchBase.includes(q) && !remark.toLowerCase().includes(q)) continue;
      const cat = decorated.category ?? decorated.section;
      counts.set(cat, (counts.get(cat) ?? 0) + 1);
      if (cat === activeCategory) active.push(decorated);
      else if (q) cross.push(decorated);
    }
    return { rows: active, crossCategoryRows: cross, categoryCounts: counts };
  }, [baseRows, apiAccessRemarks, filter, activeCategory]);

  const openCreate = () => {
    feedback.clearNotice(); setError(''); setEditingRow(null); setDialogCategory(activeCategory);
    setDialogDraft({ ...createProviderDraft(activeCategory), ...(activeDefinition.openAi ? { groupKeys: [providerKeyDraft({ 'api-key': '' })] } : {}) });
    setDialogOpen(true);
  };
  const openEdit = useCallback((row: ProviderRow) => {
    feedback.clearNotice(); setError(''); setEditingRow(row); setDialogCategory(row.category ?? row.section); setDialogDraft(draftFromRow(row)); setDialogOpen(true);
  }, [feedback]);

  const persistEntryRemarks = async (section: ProviderSection, previous: Record<string, unknown>[], next: Record<string, unknown>[], edited?: { row: ProviderRow; remark: string }) => {
    const prevRows = providerRowsFromGroups(section, previous);
    const prevLocators = prevRows.flatMap((row) => [apiAccessRemarkLocatorFromRow(row), apiAccessRemarkLocatorFromRecord(section, row.source!.group)]);
    const resolved = await resolveApiAccessRemarks({ queries: prevLocators.map((loc) => ({ providerSection: section, ...loc })) });
    const prevRemarks = new Map(prevRows.map((row, i) => [providerRemarkIdentity(section, apiAccessRemarkLocatorFromRow(row)), resolved[i * 2] || resolved[i * 2 + 1] || '']));
    const nextRows = providerRowsFromGroups(section, next);
    const allRecords = nextRows.map(apiAccessRemarkLocatorFromRow);
    const byRemark = new Map<string, ApiAccessRemarkLocator[]>();
    for (const row of nextRows) {
      const locator = apiAccessRemarkLocatorFromRow(row);
      const isEdited = edited && row.source?.groupIndex === edited.row.source?.groupIndex && row.source?.keyIndex === edited.row.source?.keyIndex;
      const remark = isEdited ? edited.remark : prevRemarks.get(providerRemarkIdentity(section, locator)) ?? '';
      byRemark.set(remark, [...(byRemark.get(remark) ?? []), locator]);
    }
    if (!byRemark.size) byRemark.set('', []);
    let first = true;
    for (const [remark, updatedRecords] of byRemark) {
      await saveApiAccessRemark({ update: { providerSection: section, previousRecords: first ? prevLocators : [], records: updatedRecords, allRecords, remark } });
      first = false;
    }
  };

  const saveProvider = async (nextDraft: ProviderDraft): Promise<ProviderSaveResult> => {
    const targetCategory = editingRow?.category ?? dialogCategory;
    const def = definitionFor(targetCategory);
    const targetSection = def.section;
    const prepared = applyProviderRemarkIdentity(targetCategory, applyProviderPreset(targetCategory, nextDraft));
    const preparedForSave = { ...prepared, models: prepared.models.filter((m) => m.name.trim()) };
    const baseUrlRequired = def.openAi || def.section === 'codex-api-key';
    const parsedApiKeys = def.openAi ? (prepared.groupKeys ?? []).map(({ value }) => readString(value, 'api-key').trim()) : parseProviderApiKeys(prepared.apiKey);
    if (def.openAi && (!prepared.name.trim() || prepared.name.trim().length > 80 || /[\u0000-\u001f\u007f]/.test(prepared.name))) return { saved: false, target: 'form', error: t('apiAccess.entries.nameRequired') };
    const invalidKey = validateProviderGroupKeys(prepared.groupKeys ?? []);
    if (invalidKey) return { saved: false, target: 'form', error: t('apiAccess.groups.invalidKey', { field: invalidKey }) };
    if ((!def.openAi && parsedApiKeys.length !== 1) || (baseUrlRequired && !prepared.baseUrl.trim())) return { saved: false, target: 'form', error: t(def.openAi ? 'apiAccess.error.requiredAll' : baseUrlRequired ? 'apiAccess.error.requiredBaseKey' : 'apiAccess.error.requiredKey') };
    if (targetCategory === 'deepseek' && preparedForSave.models.length === 0) return { saved: false, target: 'models', error: t('apiAccess.error.modelsRequired') };
    if (Array.from(prepared.remark.trim()).length > 80 || /[\u0000-\u001f\u007f]/.test(prepared.remark)) return { saved: false, target: 'form', error: t('apiAccess.error.remarkInvalid') };

    let baseUrl = prepared.baseUrl.trim(), proxyUrl = prepared.proxyUrl ?? '', providerHeaders: Record<string, string> = {};
    try {
      if (baseUrl) baseUrl = normalizeBaseUrl(baseUrl);
      if (prepared.proxyUrlEdited !== false) { try { proxyUrl = normalizeProviderProxyUrl(proxyUrl); } catch { throw new Error(t('apiAccess.error.proxyUrlInvalid')); } }
      if (baseUrlRequired && !baseUrl) throw new Error(t('apiAccess.error.baseRequired', { provider: providerLabel(def) }));
      providerHeaders = parseProviderHeaders(prepared.headersText ?? '');
    } catch (err) { return { saved: false, target: 'form', error: requestErrorMessage(err) }; }

    setBusy(true); setError('');
    try {
      let draftToSave: ProviderDraft = { ...preparedForSave, baseUrl, proxyUrl };
      if (def.openAi && targetCategory !== 'deepseek' && !editingRow && draftToSave.models.length === 0) {
        try {
          const fetched = await fetchModels('openai', baseUrl, parsedApiKeys[0] ?? '', undefined,
            prepared.groupKeys?.[0] ? providerHeadersFromRecord(effectiveProviderKey({ headers: providerHeaders }, serializeProviderKey(prepared.groupKeys[0]))) : providerHeaders,
            undefined, readString(providerDraftConnection(draftToSave, prepared.groupKeys?.[0]), 'proxy-url'));
          if (!fetched.length) throw new Error(t('apiAccess.error.noModels'));
          draftToSave = applyProviderPreset(targetCategory, { ...draftToSave, models: fetched });
        } catch (err) { return { saved: false, target: 'models', error: requestErrorMessage(err) }; }
      }
      const current = await providerGroupsApi.get(targetSection);
      const location = editingRow?.source ? locateProviderEntry(current, editingRow.source) : undefined;
      const savedRecord = def.openAi ? buildProviderGroupRecord(targetSection, draftToSave, editingRow?.record) : buildProviderKeyRecord(targetSection, draftToSave, editingRow?.record);
      const currentEntries = providerRowsFromGroups(targetSection, current);
      const targetIdx = location ? currentEntries.findIndex((r) => r.source?.groupIndex === location.groupIndex && r.source?.keyIndex === location.keyIndex) : -1;
      if (hasDuplicateProviderRecord(targetSection, currentEntries.map((r) => r.record), [savedRecord], targetIdx)) throw new Error(t('apiAccess.error.duplicate'));
      const nextList = editingRow?.source ? updateProviderEntry(current, editingRow.source, editingRow.record, savedRecord) : appendProviderEntry(current, targetCategory === 'deepseek' ? 'deepseek' : targetSection, savedRecord);
      await providerGroupsApi.put(targetSection, nextList.map(stripResponseFields));
      const detached = location && nextList.length > current.length;
      const savedGroupIdx = location ? location.groupIndex + (detached ? 1 : 0) : nextList.length - 1;
      const savedKeyIdx = def.openAi ? undefined : location && !detached ? location.keyIndex : 0;
      const savedRow = providerRowsFromGroups(targetSection, nextList).find((r) => r.source?.groupIndex === savedGroupIdx && r.source?.keyIndex === savedKeyIdx)!;
      await persistEntryRemarks(targetSection, current, nextList, { row: savedRow, remark: draftToSave.remark });
      setNotice(editingRow ? t('apiAccess.notice.updated') : t('apiAccess.notice.added'));
      await loadProviders();
      return { saved: true };
    } catch (err) { return { saved: false, target: 'form', error: requestErrorMessage(err) }; } finally { setBusy(false); }
  };

  const mutateSection = async (section: ProviderSection, compute: (latest: Record<string, unknown>[]) => Record<string, unknown>[] | null, opts?: { fullReload?: boolean; noticeKey?: MessageKey; reloadOnError?: boolean; rethrow?: boolean }) => {
    setBusy(true); setError('');
    if (opts?.noticeKey) feedback.clearNotice(); else setNotice('');
    try {
      const latest = await providerGroupsApi.get(section);
      const next = compute(latest);
      if (!next) return;
      await providerGroupsApi.put(section, next);
      await persistEntryRemarks(section, latest, next);
      if (opts?.noticeKey) setNotice({ key: opts.noticeKey });
      await loadProviders(Boolean(opts?.fullReload));
    } catch (err) {
      if (opts?.reloadOnError) await loadProviders(false);
      setNotice(requestErrorMessage(err), 'error');
      if (opts?.rethrow) throw err;
    } finally { setDragOverId(null); setBusy(false); }
  };

  const deleteRow = async (row: ProviderRow) => {
    if (!(await askConfirmation({ title: t('common.delete'), message: t('apiAccess.deleteConfirm', { remark: row.remark || row.name }), confirmText: t('common.delete'), variant: 'danger' }))) return;
    await mutateSection(row.section, (cur) => { if (!row.source) throw new Error(t('apiAccess.error.stale')); return removeProviderEntry(cur, row.source); }, { fullReload: true, noticeKey: 'apiAccess.notice.deleted' });
  };

  const toggleProviderModel = async (row: ProviderRow, modelName: string, enabled: boolean) => {
    let nextRow: ProviderRow | null = null;
    await mutateSection(row.section, (latest) => {
      if (!row.source) throw new Error(t('apiAccess.error.stale'));
      const location = locateProviderEntry(latest, row.source);
      const nextRec = providerRecordWithModelEnabledState(row.section, row.record, modelName, enabled);
      if (!nextRec) return null;
      const next = updateProviderEntry(latest, row.source, row.record, nextRec);
      const detached = next.length > latest.length;
      const nextGroupIdx = location.groupIndex + (detached ? 1 : 0);
      const nextKeyIdx = row.source.keyIndex === undefined ? undefined : detached ? 0 : location.keyIndex;
      const matched = providerRowsFromGroups(row.section, next).find(
        (r) => r.source?.groupIndex === nextGroupIdx && r.source?.keyIndex === nextKeyIdx,
      );
      nextRow = matched ? { ...matched, authIndex: row.authIndex, remark: row.remark } : null;
      return next;
    }, { rethrow: true });
    if (nextRow) {
      const updatedRow: ProviderRow = nextRow;
      setHealthDialogRow((cur) => (cur && providerHealthIdentity(cur) === providerHealthIdentity(row) ? updatedRow : cur));
    }
  };

  const toggleProvider = async (row: ProviderRow) => {
    setBusy(true); setError(''); setNotice('');
    try {
      const latest = await providerGroupsApi.get(row.section);
      if (!row.source) throw new Error(t('apiAccess.error.stale'));
      const next = updateProviderEntry(latest, row.source, row.record, providerRecordWithDisabledState(row.section, row.record, !row.disabled));
      await providerGroupsApi.put(row.section, next);
      await persistEntryRemarks(row.section, latest, next);
      await loadProviders(false);
    } catch (err) { setNotice(requestErrorMessage(err), 'error'); } finally { setBusy(false); }
  };

  const reorderProviders = async (source: ProviderRow, target: ProviderRow) => {
    if (source.section !== target.section || source.index === target.index) return;
    await mutateSection(source.section, (latest) => {
      if (!source.source || !target.source) throw new Error(t('apiAccess.error.stale'));
      return reorderProviderEntries(latest, source.section, source.source, target.source, rows.map((r) => r.source!));
    }, { reloadOnError: true });
  };

  const handleDragEnd = (event: DragEndEvent) => {
    setDragOverId(null);
    const source = rows.find((r) => providerDragId(r) === String(event.active.id));
    const target = rows.find((r) => providerDragId(r) === String(event.over?.id ?? ''));
    if (source && target && source.index !== target.index) void reorderProviders(source, target);
  };

  const addActionLabel = t(activeDefinition.openAi ? 'apiAccess.entries.addProvider' : 'apiAccess.entries.addKey');
  const rowHandlers = { busy, onHealth: openHealthDialog, onToggle: (r: ProviderRow) => void toggleProvider(r), onEdit: openEdit, onDelete: (r: ProviderRow) => void deleteRow(r) };

  return (
    <section className="page management-page api-access-page">
      {confirmationDialog}
      {error ? <MessageNotice message={error} onDismiss={() => setError('')} /> : null}
      <div className="provider-workbench real-provider-workbench">
        <aside className="panel provider-category-panel">
          {providerDefinitions.map((def) => {
            const count = categoryCounts.get(def.id) ?? 0;
            return (
              <button type="button" key={def.id} className={def.id === activeCategory ? 'active' : ''} data-empty={count === 0 ? 'true' : undefined} aria-pressed={def.id === activeCategory}
                onClick={() => { setActiveCategory(def.id); writeSelectedCategory(def.id); feedback.clearNotice(); }} disabled={busy}>
                <img src={def.icon} alt="" className="provider-logo" data-monochrome={def.id === 'openai-compatibility' || def.id === 'xai-api-key' ? 'true' : undefined} />
                <span title={providerLabel(def)}>{providerLabel(def)}</span>
                <strong>{count}</strong>
              </button>
            );
          })}
        </aside>

        <section className="panel provider-resource-panel">
          <div className="management-panel-heading">
            <div>
              <h2 title={providerLabel(activeDefinition)}>{providerLabel(activeDefinition)}</h2>
              <span>{t(activeDefinition.openAi ? 'apiAccess.entries.summaryProviders' : 'apiAccess.entries.summaryKeys', { count: rows.length })}</span>
            </div>
            <SearchInput containerClassName="management-toolbar compact-toolbar api-access-search" value={filter} onChange={setFilter} placeholder={t('apiAccess.search')} aria-label={t('apiAccess.search')} clearLabel={t('common.clear')} />
            <div className="api-access-heading-tools">
              <Button variant="secondary" size="compact" onClick={() => void loadProviders()} disabled={loading || busy} icon={<RefreshCw size={16} aria-hidden="true" />}>{t('common.refresh')}</Button>
              <Button variant="primary" size="compact" onClick={openCreate} disabled={loading || busy} icon={<Plus size={16} aria-hidden="true" />}>{addActionLabel}</Button>
            </div>
          </div>

          {loading ? (
            <ResourceSkeleton variant="rows" rows={4} label={t('apiAccess.loading')} />
          ) : rows.length === 0 && crossCategoryRows.length === 0 ? (
            <EmptyState className="management-empty" icon={<Filter size={24} />} title={filter ? t('apiAccess.empty.filtered') : t('apiAccess.empty.none')}
              action={filter ? <button type="button" className="secondary-button compact-button" onClick={() => setFilter('')}>{t('ui.ux.clearFilters')}</button>
                : <button type="button" className="primary-button compact-button" disabled={busy} onClick={openCreate}><Plus size={15} aria-hidden="true" /><span>{addActionLabel}</span></button>}>
              {filter ? t('apiAccess.empty.tryKeyword') : t('apiAccess.empty.addFirst', { action: addActionLabel })}
            </EmptyState>
          ) : (
            <>
              {rows.length > 0 ? (
                <DndContext sensors={dragSensors} collisionDetection={closestCenter} onDragStart={() => setNotice('')} onDragOver={({ over }) => setDragOverId(over ? String(over.id) : null)} onDragCancel={() => setDragOverId(null)} onDragEnd={handleDragEnd}>
                  <SortableContext items={rows.map(providerDragId)} strategy={verticalListSortingStrategy}>
                    <div className="real-provider-list">
                      {rows.map((row) => {
                        const dragId = providerDragId(row);
                        return (
                          <SortableProviderRow key={dragId} row={row} disabled={busy || rows.length < 2} dragLabel={t('apiAccess.dragHandle', { remark: row.remark || row.name })} isDragOver={dragOverId === dragId}>
                            <ProviderRowBody row={row} {...rowHandlers} badge={Array.isArray(row.record.keys) && providerGroupStatus(row.record) === 'partial' ? <span className="state-pill">{t('apiAccess.groups.partial')}</span> : null} />
                          </SortableProviderRow>
                        );
                      })}
                    </div>
                  </SortableContext>
                </DndContext>
              ) : null}

              {crossCategoryRows.length > 0 ? (
                <div className="api-cross-category-section">
                  <div className="api-cross-category-heading"><strong>{t('ui.phase3.crossCategoryTitle', { count: crossCategoryRows.length })}</strong></div>
                  <div className="real-provider-list api-cross-category-list">
                    {crossCategoryRows.map((row) => {
                      const rowCategory: ProviderCategory = row.category ?? row.section;
                      const rowDef = definitionFor(rowCategory);
                      const catTitle = providerLabel(rowDef);
                      return (
                        <div className="real-provider-row api-cross-category-row" key={`cross-${rowCategory}-${providerDragId(row)}`}>
                          <img src={rowDef.icon} alt="" className="provider-logo api-cross-category-logo" data-monochrome={rowDef.id === 'openai-compatibility' || rowDef.id === 'xai-api-key' ? 'true' : undefined} />
                          <ProviderRowBody row={row} {...rowHandlers}
                            badge={<button type="button" className="filter-chip api-cross-category-chip" title={t('ui.phase3.switchCategory', { category: catTitle })} onClick={() => { setActiveCategory(rowCategory); writeSelectedCategory(rowCategory); }}>{catTitle}</button>} />
                        </div>
                      );
                    })}
                  </div>
                </div>
              ) : null}
            </>
          )}
        </section>
      </div>

      <ProviderSponsorSection />

      {dialogOpen ? <ApiProviderDialog activeCategory={editingRow?.category ?? dialogCategory} editingRow={editingRow} initialDraft={dialogDraft} busy={busy} onClose={() => setDialogOpen(false)} onSave={saveProvider} /> : null}
      {healthDialogRow ? (
        <ProviderHealthDialog key={healthDialogSession} row={healthDialogRow} onClose={() => setHealthDialogRow(null)}
          onModelToggle={providerSupportsModelExclusions(healthDialogRow.section) ? (m, en) => toggleProviderModel(healthDialogRow, m, en) : undefined} />
      ) : null}
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
    </section>
  );
}

type ProviderModelHealthState = { status: 'checking' } | ProviderModelHealthResult;

// Handle health actions before bubbling clicks can be intercepted on the way to the dialog portal.
const ProviderHealthModelRow = memo(function ProviderHealthModelRow({ model, state, enabled, busy, onCheck, onModelToggle }: {
  model: ModelOption;
  state?: ProviderModelHealthState;
  enabled: boolean;
  busy: boolean;
  onCheck: (model: ModelOption) => Promise<void>;
  onModelToggle?: (name: string, enabled: boolean) => void;
}) {
  const { t } = useI18n();
  const statusLabel = (state: ProviderModelHealthState | undefined) =>
    !state ? t('apiAccess.health.notChecked') : state.status === 'checking' ? t('apiAccess.health.checking') : state.status === 'budget-exhausted' ? t('apiAccess.health.budgetExhausted') : t(state.status === 'healthy' ? 'apiAccess.health.healthy' : 'apiAccess.health.failed');
  const checked = state && state.status !== 'checking' ? state : null;
  const errMsg = checked?.status === 'failed' ? checked.errorCode === 'missing-direct-key' ? t('apiAccess.health.missingDirectKey') : checked.timedOut ? t('apiAccess.health.timeout') : checked.error || t('apiAccess.health.failed') : '';
  const latencyTitle = checked?.firstTokenLatencyMs !== undefined ? t('apiAccess.health.firstTokenLatencyResult', { latency: checked.firstTokenLatencyMs }) : checked?.responseLatencyMs !== undefined ? t('apiAccess.health.responseLatencyResult', { latency: checked.responseLatencyMs }) : errMsg || undefined;
  const latencyInline = checked?.firstTokenLatencyMs !== undefined ? t('apiAccess.health.firstTokenInline', { latency: checked.firstTokenLatencyMs }) : checked?.responseLatencyMs !== undefined ? t('apiAccess.health.responseInline', { latency: checked.responseLatencyMs }) : '';
  return (
    <div className={`provider-health-model-row ${checked?.status === 'failed' ? 'failed' : ''}${enabled ? '' : ' disabled'}`}>
      <div className="provider-health-model-name">
        <strong title={model.name}>{model.name}</strong>
        {errMsg ? <small className="error" title={errMsg}>{errMsg}</small> : (model.alias || model.displayName) ? <small title={model.alias || model.displayName}>{model.alias || model.displayName}</small> : null}
      </div>
      {onModelToggle ? (
        <label className="provider-health-toggle">
          <span>{t(enabled ? 'apiAccess.status.enabled' : 'apiAccess.status.disabled')}</span>
          <Switch checked={enabled} disabled={busy} aria-label={t('apiAccess.health.toggleAria', { model: model.name, action: t(enabled ? 'common.disable' : 'common.enable') })}
            onChange={() => onModelToggle(model.name, !enabled)} />
        </label>
      ) : null}
      <span className={`state-pill provider-health-pill provider-health-model-pill ${state?.status === 'checking' ? 'checking' : checked?.status === 'healthy' ? 'success' : checked?.status === 'failed' ? 'error' : checked?.status === 'budget-exhausted' ? 'warning' : ''}`} title={checked?.status === 'budget-exhausted' ? t('apiAccess.health.budgetExhaustedDetail') : latencyTitle}>
        {statusLabel(state)}{latencyInline ? ` · ${latencyInline}` : ''}
      </span>
      <button type="button" className="secondary-button compact-button provider-health-single-button" onClickCapture={() => void onCheck(model)} disabled={busy || state?.status === 'checking'}>
        {t(checked ? 'apiAccess.health.retryOne' : 'apiAccess.health.checkOne')}
      </button>
    </div>
  );
});

function ProviderHealthDialog({ row: baseRow, onClose, onModelToggle }: { row: ProviderRow; onClose: () => void; onModelToggle?: (modelName: string, enabled: boolean) => Promise<void> }) {
  const { t } = useI18n();
  const groupKeys = useMemo(() => providerGroupKeys(baseRow.record), [baseRow.record]);
  const [selectedKeyIdx, setSelectedKeyIdx] = useState(0);
  const row = useMemo(() => {
    const key = groupKeys[selectedKeyIdx];
    if (!key) return baseRow;
    const record = effectiveProviderKey(baseRow.record, key);
    return { ...baseRow, record, apiKey: readString(key, 'api-key'), apiKeys: [readString(key, 'api-key')], authIndex: readString(key, 'auth-index', 'authIndex'), models: modelsFromRecord(record.models) };
  }, [baseRow, groupKeys, selectedKeyIdx]);

  const configuredModelsKey = useMemo(
    () => row.models.map((m) => `${m.name}\u0000${m.alias ?? ''}\u0000${m.displayName ?? ''}`).join('\u0001'),
    [row.models],
  );
  const configuredModels = useMemo(() => {
    return mergeProviderHealthModels([], row.models);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [configuredModelsKey]);
  const [models, setModels] = useState<ModelOption[]>(configuredModels);
  const [modelLoading, setModelLoading] = useState(true);
  const [modelError, setModelError] = useState('');
  const [search, setSearch] = useState('');
  const [results, setResults] = useState<Record<string, ProviderModelHealthState>>({});
  const [checkingAll, setCheckingAll] = useState(false);
  const [modelEnabled, setModelEnabled] = useState<Record<string, boolean>>({});
  const controllerRef = useRef<AbortController | null>(null);
  const probeGroupRef = useRef('');

  const healthProvider = row.category === 'deepseek' ? 'deepseek' : providerModelType(row.section, row.record);
  const healthHeaders = useMemo(() => providerHeadersFromRecord(row.record), [row.record]);
  const healthHeadersKey = JSON.stringify(healthHeaders);
  const healthProxyUrl = readString(row.record, 'proxy-url');
  const healthApiKeysKey = row.apiKeys.join('\u0000');
  const healthOptions = useMemo<ProviderHealthCheckOptions>(() => ({
    provider: healthProvider,
    baseUrl: row.baseUrl, apiKeys: row.apiKeys, authIndex: row.authIndex,
    customHeaders: healthHeaders, proxyUrl: healthProxyUrl, timeoutMs: PROVIDER_HEALTH_TIMEOUT_MS,
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }), [healthProvider, row.baseUrl, healthApiKeysKey, row.authIndex, healthHeadersKey, healthProxyUrl]);

  useEffect(() => {
    const controller = new AbortController();
    const probeGroup = createHealthProbeGroup();
    controllerRef.current = controller;
    probeGroupRef.current = probeGroup;
    setModels(configuredModels); setResults({}); setCheckingAll(false); setModelEnabled({});
    // Discovery only enriches configured models. Probes can start before it finishes.
    setModelLoading(true); setModelError('');
    const discoveryController = new AbortController();
    const discovery = fetchModels(
      healthOptions.provider, healthOptions.baseUrl, healthOptions.apiKeys.find((k) => k.trim()) ?? '',
      healthOptions.authIndex, healthOptions.customHeaders, healthOptions.timeoutMs, healthOptions.proxyUrl,
      discoveryController.signal,
    );
    void raceWithAbortAndTimeout(discovery, PROVIDER_HEALTH_TIMEOUT_MS, controller.signal)
      .then((discovered) => { if (!controller.signal.aborted) setModels(mergeProviderHealthModels(discovered, configuredModels)); })
      .catch((err) => { if (!controller.signal.aborted) setModelError(String(err).replace(/^Error:\s*/i, '')); })
      .finally(() => {
        discoveryController.abort();
        if (!controller.signal.aborted) setModelLoading(false);
      });
    return () => { controller.abort(); discoveryController.abort(); cancelHealthProbes(probeGroup); };
  }, [configuredModels, healthOptions, selectedKeyIdx]);

  const visibleModels = useMemo(() => { const q = search.trim().toLowerCase(); return q ? models.filter((m) => modelSearchText(m).includes(q)) : models; }, [models, search]);
  const summary = useMemo(() => {
    let checked = 0, healthy = 0, failed = 0, exhausted = 0, checking = false;
    for (const r of Object.values(results)) {
      if (r.status === 'checking') { checking = true; continue; }
      checked += 1;
      if (r.status === 'healthy') healthy += 1;
      else if (r.status === 'failed') failed += 1;
      else if (r.status === 'budget-exhausted') exhausted += 1;
    }
    return { checked, healthy, failed, exhausted, checking };
  }, [results]);

  const excludedModels = useMemo(() => new Set(
    models.filter((model) => isModelExcluded(row.record, model.name)).map((model) => model.name),
  ), [models, row.record]);
  const toggleModel = useCallback((name: string, enabled: boolean) => {
    const key = name.toLowerCase();
    setModelEnabled((cur) => ({ ...cur, [key]: enabled }));
    void onModelToggle?.(name, enabled).catch(() => setModelEnabled((cur) => ({ ...cur, [key]: !enabled })));
  }, [onModelToggle]);
  const checkOneModel = useCallback(async (model: ModelOption) => {
    const signal = controllerRef.current?.signal;
    const probeGroup = probeGroupRef.current;
    if (!signal || signal.aborted) return;
    const key = model.name.toLowerCase();
    const saveResult = (result: ProviderModelHealthResult) => setResults((cur) => ({ ...cur, [key]: result }));
    setResults((cur) => ({ ...cur, [key]: { status: 'checking' } }));
    try {
      const res = await checkProviderModelHealth(healthOptions, model.name, signal, probeGroup);
      if (!signal.aborted) saveResult(res);
    } catch (error) {
      if (!signal.aborted) {
        const message = error instanceof Error ? error.message.trim() || error.name : String(error).replace(/^Error:\s*/i, '').trim();
        saveResult({
          model: model.name, status: 'failed', success: false,
          error: message, timedOut: /timed?\s*out|timeout|deadline has elapsed|超时/i.test(message),
        });
      }
    }
  }, [healthOptions]);
  const checkAllModels = async () => {
    const signal = controllerRef.current?.signal;
    const probeGroup = probeGroupRef.current;
    if (!models.length || checkingAll || !signal || signal.aborted) return;
    setCheckingAll(true);
    setResults(Object.fromEntries(models.map((m) => [m.name.toLowerCase(), { status: 'checking' } satisfies ProviderModelHealthState])));
    // Coalesce bursts of fast responses, but publish the last results before enabling retries.
    const pending = new Map<string, ProviderModelHealthResult>();
    let timer: number | undefined;
    const flush = () => {
      timer = undefined;
      if (signal.aborted || !pending.size) return;
      const batch = Object.fromEntries(pending);
      pending.clear();
      setResults((cur) => ({ ...cur, ...batch }));
    };
    try {
      await checkProviderModelsHealth(healthOptions, models, (result) => {
        pending.set(result.model.toLowerCase(), result);
        timer ??= window.setTimeout(flush, 50);
      }, undefined, signal, probeGroup);
    } finally {
      window.clearTimeout(timer);
      if (!signal.aborted) {
        flush();
        setCheckingAll(false);
      }
    }
  };
  return (
    <Dialog className="model-discovery-dialog provider-health-dialog" backdropClassName="model-discovery-backdrop" labelledBy="provider-health-title" onClose={onClose} dismissOnBackdrop>
      <div className="model-discovery-header">
        <div><h2 id="provider-health-title">{t('apiAccess.health.title')}</h2><span>{t('apiAccess.health.description', { provider: row.remark || row.name })}</span></div>
        <button type="button" className="icon-button quiet" onClickCapture={onClose} title={t('common.close')} aria-label={t('common.close')}><X size={18} aria-hidden="true" /></button>
      </div>
      {groupKeys.length ? (
        <label className="provider-health-key-selector">
          <span>{t('apiAccess.groups.healthKey')}</span>
          <Select value={selectedKeyIdx} onChange={(e) => setSelectedKeyIdx(Number(e.currentTarget.value))}>
            {groupKeys.map((entry, i) => <option key={i} value={i}>{t('apiAccess.groups.keyNumber', { number: i + 1 })} · {maskSecret(readString(entry, 'api-key'))}</option>)}
          </Select>
        </label>
      ) : null}
      <SearchInput containerClassName="model-discovery-search" value={search} onChange={setSearch} placeholder={t('apiAccess.health.search')} aria-label={t('apiAccess.health.search')} />
      <div className="provider-health-overview">
        <p>{t('apiAccess.health.warning')}</p>
        <span>{t('apiAccess.health.summary', { checked: summary.checked, total: models.length, healthy: summary.healthy, failed: summary.failed })}{summary.exhausted ? ` · ${t('apiAccess.health.budgetSummary', { count: summary.exhausted })}` : ''}</span>
        {modelLoading ? <small>{t('apiAccess.health.loadingModels')}</small> : null}
      </div>
      {modelError ? (
        <InlineNotice
          notice={{ owner: 'provider-health', tone: 'error', message: t('apiAccess.health.modelLoadFailed', { error: modelError }) }}
          onDismiss={() => setModelError('')}
        />
      ) : null}
      <div className="model-discovery-list provider-health-model-list">
        {modelLoading && !models.length ? (
          <div className="model-discovery-message"><LoaderCircle size={20} className="spin" /><strong>{t('apiAccess.health.loadingModels')}</strong></div>
        ) : !visibleModels.length ? (
          <div className="model-discovery-message"><strong>{models.length ? t('apiAccess.health.noMatch') : t('apiAccess.health.noModel')}</strong></div>
        ) : visibleModels.map((model) => {
          const key = model.name.toLowerCase();
          return (
            <ProviderHealthModelRow key={model.name} model={model} state={results[key]}
              enabled={modelEnabled[key] ?? !excludedModels.has(model.name)} busy={checkingAll}
              onCheck={checkOneModel} onModelToggle={onModelToggle ? toggleModel : undefined} />
          );
        })}
      </div>
      <div className="model-discovery-actions provider-health-actions">
        <button type="button" className="secondary-button compact-button" onClickCapture={onClose}>{t('common.close')}</button>
        <button type="button" className="primary-button compact-button" onClickCapture={() => void checkAllModels()} disabled={checkingAll || !models.length || summary.checking}>
          {checkingAll ? t('apiAccess.health.checkingProgress', { checked: summary.checked, total: models.length }) : t('apiAccess.health.checkAll')}
        </button>
      </div>
    </Dialog>
  );
}

/** Shared tag/rule chip input used for both quick model exclusions and thinking levels. */
function TagListInput({ className, title, description, placeholder, inputAriaLabel, addLabel, emptyLabel, items, value, disabled, onChange, onAdd, onRemove, removeTitle, removeAria }: {
  className: string; title: string; description: string; placeholder: string; inputAriaLabel?: string;
  addLabel: string; emptyLabel: string; items: string[]; value: string; disabled?: boolean;
  onChange: (v: string) => void; onAdd: () => void; onRemove: (item: string) => void; removeTitle: (item: string) => string; removeAria: (item: string) => string;
}) {
  return (
    <div className={className}>
      <div className="thinking-level-heading"><strong>{title}</strong><span>{description}</span></div>
      <div className="thinking-level-entry">
        <input value={value} onChange={(e) => onChange(e.currentTarget.value)} onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); onAdd(); } }} placeholder={placeholder} aria-label={inputAriaLabel} disabled={disabled} />
        <button type="button" className="secondary-button compact-button" onClick={onAdd} disabled={disabled || !value.trim()}><Plus size={14} aria-hidden="true" />{addLabel}</button>
      </div>
      {items.length > 0 ? (
        <div className="thinking-level-tags">
          {items.map((item) => <span key={item}>{item}<button type="button" onClick={() => onRemove(item)} title={removeTitle(item)} aria-label={removeAria(item)} disabled={disabled}><X size={12} aria-hidden="true" /></button></span>)}
        </div>
      ) : <small className="thinking-level-empty">{emptyLabel}</small>}
    </div>
  );
}

export function ApiProviderDialog({ activeCategory, editingRow, initialDraft, busy, onClose, onSave }: {
  activeCategory: ProviderCategory; editingRow: ProviderRow | null; initialDraft: ProviderDraft;
  busy: boolean; onClose: () => void; onSave: (draft: ProviderDraft) => Promise<ProviderSaveResult>;
}) {
  const { t } = useI18n();
  const def = definitionFor(activeCategory);
  const activeSection = def.section;
  const [draft, setDraft] = useState<ProviderDraft>(initialDraft);
  const grouped = Boolean(draft.groupKeys);
  const [keyVisible, setKeyVisible] = useState(false);
  const [discoveryKeyId, setDiscoveryKeyId] = useState(initialDraft.groupKeys?.[0]?.id ?? '');
  const [modelLoading, setModelLoading] = useState(false);
  const [modelError, setModelError] = useState('');
  const [formError, setFormError] = useState('');
  const [discoveredModels, setDiscoveredModels] = useState<ModelOption[] | null>(null);
  const [modelDiscoveryOpen, setModelDiscoveryOpen] = useState(false);
  const [thinkingLevelInput, setThinkingLevelInput] = useState('');
  const [excludedRuleInput, setExcludedRuleInput] = useState('');
  const [selectedModelNames, setSelectedModelNames] = useState<Set<string>>(() => new Set(mergeModelOptions(initialDraft.models).map((m) => m.name.toLowerCase())));
  const [modelKeys, setModelKeys] = useState<number[]>(() => initialDraft.models.map((_, i) => i + 1));
  const nextModelKeyRef = useRef(initialDraft.models.length + 1);
  const modelCardRef = useRef<HTMLDivElement>(null);
  const discoveryInitRef = useRef(false);
  const discoveryReqRef = useRef(0);

  const closeModelDiscovery = useCallback(() => { discoveryReqRef.current += 1; setModelLoading(false); setModelDiscoveryOpen(false); }, []);
  useEffect(() => () => { discoveryReqRef.current += 1; }, []);
  const invalidateDiscovery = () => { discoveryReqRef.current += 1; setModelLoading(false); setModelError(''); setDiscoveredModels(null); };

  const modelOptions = useMemo(() => mergeModelOptions(discoveredModels ?? [], draft.models), [discoveredModels, draft.models]);
  const upstreamModelNames = useMemo(() => discoveredModels && new Set(discoveredModels.map((m) => m.name.toLowerCase())), [discoveredModels]);
  const configuredModels = useMemo(() => draft.models.filter((m) => m.name.trim()), [draft.models]);
  const selectedModels = useMemo(() => modelOptions.filter((m) => selectedModelNames.has(m.name.toLowerCase())), [modelOptions, selectedModelNames]);
  const unselectedModels = useMemo(() => modelOptions.filter((m) => !selectedModelNames.has(m.name.toLowerCase())), [modelOptions, selectedModelNames]);
  const excludedModelRules = useMemo(() => (draft.excludedModelsText ?? '').split(/\r?\n|,/).map((r) => r.trim()).filter((r) => r && r !== '*'), [draft.excludedModelsText]);

  const updateText = (field: 'name' | 'apiKey' | 'remark' | 'baseUrl' | 'proxyUrl' | 'priority' | 'prefix' | 'headersText' | 'excludedModelsText' | 'cloakMode' | 'cloakSensitiveWordsText', value: string) => {
    setFormError('');
    if (field === 'apiKey' || field === 'baseUrl' || field === 'headersText' || field === 'proxyUrl') invalidateDiscovery();
    setDraft((cur) => ({ ...cur, [field]: value, ...(field === 'proxyUrl' ? { proxyUrlEdited: true, proxyUrlMixed: false } : {}), ...(field === 'excludedModelsText' ? { modelSelectionCatalog: undefined } : {}) }));
  };
  const updateBool = (field: 'websockets' | 'cloakStrictMode', value: boolean) => { setFormError(''); setDraft((cur) => ({ ...cur, [field]: value })); };
  const updateOptBool = (field: 'disableCooling' | 'cloakCacheUserId', value: string) => { setFormError(''); setDraft((cur) => ({ ...cur, [field]: value === '' ? null : value === 'true' })); };

  const updateModels = (fn: (models: ModelOption[]) => ModelOption[]) => setDraft((cur) => {
    const models = fn(cur.models);
    return { ...cur, models, excludedModelsText: cur.modelSelectionCatalog && models.some((m) => m.name.trim()) ? exclusionsForModelSelection(cur.excludedModelsText ?? '', cur.modelSelectionCatalog, models) : cur.excludedModelsText };
  });

  const discoverModels = async () => {
    if ((activeSection === 'codex-api-key' || activeSection === 'openai-compatibility') && !draft.baseUrl.trim()) { setModelError(t('apiAccess.error.enterBaseUrl')); return; }
    const reqId = ++discoveryReqRef.current;
    setModelLoading(true); setModelError('');
    try {
      const provider: ModelProvider = activeCategory === 'deepseek' ? 'deepseek' : providerModelType(def.section);
      const selectedKey = draft.groupKeys?.find((k) => k.id === discoveryKeyId) ?? draft.groupKeys?.[0];
      const conn = selectedKey ? providerDraftConnection(draft, selectedKey) : null;
      const apiKey = conn ? readString(conn, 'api-key') : draft.apiKey.split(/\r?\n/).map((v) => v.trim()).find(Boolean) ?? '';
      const fetched = await fetchModels(provider, draft.baseUrl, apiKey, conn ? readString(selectedKey!.value, 'auth-index', 'authIndex') || undefined : editingRow?.authIndex, conn ? providerHeadersFromRecord(conn) : parseProviderHeaders(draft.headersText ?? ''), undefined, conn ? readString(conn, 'proxy-url') : draft.proxyUrl);
      if (reqId !== discoveryReqRef.current) return;
      const models = mergeModelOptions(applyProviderPreset(activeCategory, { ...draft, models: fetched }).models);
      const init = discoveryInitRef.current;
      setDiscoveredModels(models);
      setSelectedModelNames((cur) => (init ? reconcileModelSelection(models, draft.models, cur, 'refresh') : modelSelectionForDiscovery(draft.models, models, draft.excludedModelsText ?? '')));
      discoveryInitRef.current = true;
    } catch (err) { if (reqId === discoveryReqRef.current) setModelError(requestErrorMessage(err)); }
    finally { if (reqId === discoveryReqRef.current) setModelLoading(false); }
  };

  const openModelDiscovery = () => {
    if ((activeSection === 'codex-api-key' || activeSection === 'openai-compatibility') && !draft.baseUrl.trim()) { setModelError(t('apiAccess.error.baseBeforeModels')); return; }
    discoveryInitRef.current = false;
    setSelectedModelNames(modelSelectionForDiscovery(draft.models, discoveredModels ?? [], draft.excludedModelsText ?? ''));
    setModelDiscoveryOpen(true);
    void discoverModels();
  };

  const applyModelSelection = () => {
    if (modelLoading || !selectedModels.length) return;
    const byName = new Map<string, ModelOption[]>();
    for (const m of draft.models) { const k = m.name.trim().toLowerCase(); const list = byName.get(k); if (list) list.push(m); else byName.set(k, [m]); }
    const nextModels = selectedModels.flatMap((sel) => byName.get(sel.name.toLowerCase()) ?? [sel]);
    setDraft((cur) => {
      const curByName = new Map<string, ModelOption[]>();
      for (const m of cur.models) { const k = m.name.trim().toLowerCase(); const list = curByName.get(k); if (list) list.push(m); else curByName.set(k, [m]); }
      const merged = selectedModels.flatMap((sel) => curByName.get(sel.name.toLowerCase()) ?? [sel]);
      return {
        ...cur,
        models: merged,
        modelSelectionCatalog: activeSection === 'openai-compatibility' ? undefined : discoveredModels ?? cur.modelSelectionCatalog,
        excludedModelsText: activeSection === 'openai-compatibility' || discoveredModels === null ? cur.excludedModelsText : exclusionsForModelSelection(cur.excludedModelsText ?? '', discoveredModels, selectedModels),
      };
    });
    setModelKeys(Array.from({ length: nextModels.length }, () => nextModelKeyRef.current++));
    closeModelDiscovery();
  };

  const moveDiscoveryModels = (ms: ModelOption[], sel: boolean) => {
    discoveryInitRef.current = true;
    setSelectedModelNames((cur) => { const next = new Set(cur); ms.forEach((m) => (sel ? next.add(m.name.toLowerCase()) : next.delete(m.name.toLowerCase()))); return next; });
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault(); setFormError('');
    const res = await onSave(draft);
    if (res.saved) { onClose(); return; }
    if (res.target === 'models') { setModelError(res.error); window.requestAnimationFrame(() => modelCardRef.current?.scrollIntoView({ behavior: 'smooth', block: 'center' })); return; }
    setFormError(res.error);
  };

  const hasExclusions = activeSection !== 'openai-compatibility' && Boolean(draft.excludedModelsText?.trim());
  const modelSummaryTitle = configuredModels.length ? t('apiAccess.models.selected', { count: configuredModels.length }) : activeCategory === 'deepseek' ? t('apiAccess.models.selectionRequired') : hasExclusions ? t('apiAccess.models.restricted') : t(activeSection === 'openai-compatibility' ? 'apiAccess.models.autoAll' : 'apiAccess.models.upstreamDefault');
  const modelSummaryDetail = configuredModels.length ? configuredModels.slice(0, 3).map((m) => m.name).join('、') : activeCategory === 'deepseek' ? t('apiAccess.models.selectionRequiredHint') : hasExclusions ? t('apiAccess.models.hiddenHint') : t(activeSection === 'openai-compatibility' ? 'apiAccess.models.autoHint' : 'apiAccess.models.allHint');

  return (
    <>
      <Dialog as="form" className="config-dialog management-dialog api-provider-dialog" labelledBy="api-provider-dialog-title" onSubmit={(e) => void submit(e)} onClose={onClose} closeDisabled={busy} dismissOnBackdrop>
        <div className="config-dialog-heading">
          <div><Plus size={19} aria-hidden="true" /><h2 id="api-provider-dialog-title">{t(def.openAi ? (editingRow ? 'apiAccess.entries.editProvider' : 'apiAccess.entries.addProvider') : (editingRow ? 'apiAccess.entries.editKey' : 'apiAccess.entries.addKey'))}</h2></div>
          <button type="button" className="icon-button quiet" onClick={onClose} disabled={busy} title={t('common.close')} aria-label={t('common.close')}><X size={18} aria-hidden="true" /></button>
        </div>

        <section className="provider-dialog-section">
          <h3>{t('apiAccess.entries.basic')} · {providerLabel(def)}</h3>
          <div className="provider-dialog-basic-grid">
            {def.openAi ? <label><span>{t('apiAccess.entries.name')}</span><input autoFocus value={draft.name} maxLength={80} onChange={(e) => updateText('name', e.currentTarget.value)} placeholder={t('apiAccess.entries.namePlaceholder')} /></label> : null}
            <label><span>{t('apiAccess.field.remark')}</span><input value={draft.remark} maxLength={80} onChange={(e) => updateText('remark', e.currentTarget.value)} placeholder={t('apiAccess.remarkPlaceholder')} /></label>
            <label><span>{t('apiAccess.field.baseUrl')}</span><input value={draft.baseUrl} onChange={(e) => updateText('baseUrl', e.currentTarget.value)} placeholder={t(activeCategory === 'zai' ? 'apiAccess.zai.basePlaceholder' : activeSection === 'codex-api-key' || activeSection === 'openai-compatibility' ? 'apiAccess.baseRequiredPlaceholder' : 'apiAccess.baseOptionalPlaceholder')} /></label>
          </div>
          {!def.openAi ? (
            <div className="provider-dialog-secret">
              <label><span>{t('apiAccess.field.key')}</span><input autoFocus type={keyVisible ? 'text' : 'password'} autoComplete="off" spellCheck={false} value={draft.apiKey} onChange={(e) => updateText('apiKey', e.currentTarget.value)} placeholder="sk-..." /></label>
              <button type="button" className="secondary-button compact-button" aria-pressed={keyVisible} onClick={() => setKeyVisible((v) => !v)}>{t(keyVisible ? 'apiAccess.entries.hideKey' : 'apiAccess.entries.showKey')}</button>
            </div>
          ) : null}
          {draft.groupKeys ? <ProviderGroupKeysEditor keys={draft.groupKeys} disabled={busy} onChange={(groupKeys) => { invalidateDiscovery(); setFormError(''); setDraft((cur) => ({ ...cur, groupKeys })); }} /> : null}
        </section>

        <div className="surface-section surface-muted model-config-card" ref={modelCardRef}>
          <div className="model-config-heading">
            <div><span>{t('apiAccess.models.title')}</span><small>{t('apiAccess.models.description')}</small></div>
            <button type="button" className="secondary-button compact-button" onClick={openModelDiscovery} disabled={busy}><RefreshCw size={15} />{t('apiAccess.models.fetch')}</button>
          </div>
          {(draft.groupKeys?.length ?? 0) > 1 ? (
            <label>
              <span>{t('apiAccess.entries.discoveryKey')}</span>
              <Select value={draft.groupKeys!.some((k) => k.id === discoveryKeyId) ? discoveryKeyId : draft.groupKeys![0].id} onChange={(e) => { invalidateDiscovery(); setDiscoveryKeyId(e.currentTarget.value); }}>
                {draft.groupKeys!.map((k, i) => <option value={k.id} key={k.id}>{t('apiAccess.entries.keyNumber', { number: i + 1 })} · {maskSecret(readString(k.value, 'api-key'))}</option>)}
              </Select>
            </label>
          ) : null}
          <div className={`model-config-summary surface-dashed ${configuredModels.length || hasExclusions ? 'has-models' : ''}`}><strong>{modelSummaryTitle}</strong><span>{modelSummaryDetail}</span></div>
          <div className="model-config-entries">
            {draft.models.map((model, idx) => (
              <div className="provider-model-config" key={modelKeys[idx] ?? idx}>
                <div className="model-config-entry">
                  <input value={model.name} onChange={(e) => { const name = e.currentTarget.value; updateModels((ms) => ms.map((m, i) => (i === idx ? { ...m, name } : m))); }} placeholder={t('apiAccess.models.namePlaceholder')} aria-label={t('apiAccess.models.namePlaceholder')} disabled={busy} />
                  <input value={model.alias ?? ''} onChange={(e) => { const alias = e.currentTarget.value; updateModels((ms) => ms.map((m, i) => (i === idx ? { ...m, alias } : m))); }} placeholder={t('apiAccess.models.aliasPlaceholder')} aria-label={t('apiAccess.models.aliasPlaceholder')} disabled={busy} />
                  <button type="button" className="icon-button quiet danger small-button" onClick={() => { updateModels((ms) => ms.filter((_, i) => i !== idx)); setModelKeys((ks) => ks.filter((_, i) => i !== idx)); }} disabled={busy} title={t('apiAccess.models.remove')} aria-label={t('apiAccess.models.remove')}><Trash2 size={14} /></button>
                </div>
                <ProviderModelFields section={activeSection} value={model.config ?? { ...(model.thinking ? { thinking: model.thinking } : {}) }} onChange={(config) => updateModels((ms) => ms.map((m, i) => (i === idx ? { ...m, config, thinking: isRecord(config.thinking) ? config.thinking : undefined } : m)))} />
              </div>
            ))}
            <button type="button" className="secondary-button compact-button model-config-add" onClick={() => { updateModels((ms) => [...ms, { name: '', alias: '' }]); setModelKeys((ks) => [...ks, nextModelKeyRef.current++]); }} disabled={busy}><Plus size={14} />{t('apiAccess.models.add')}</button>
          </div>
          {!def.openAi ? (
            <TagListInput className="thinking-level-config provider-excluded-quick surface-sunken" title={t('ui.phase3.excludedModelsQuickTitle')} description={t('ui.phase3.excludedModelsQuickDesc')}
              placeholder={t('ui.phase3.excludedModelsPlaceholder')} inputAriaLabel={t('ui.phase3.excludedModelsQuickTitle')} addLabel={t('ui.phase3.excludedModelsAdd')} emptyLabel={t('ui.phase3.excludedModelsEmpty')}
              items={excludedModelRules} value={excludedRuleInput} disabled={busy} onChange={setExcludedRuleInput}
              onAdd={() => { const rule = excludedRuleInput.trim(); if (!rule || rule === '*') return; if (!excludedModelRules.some((r) => r.toLowerCase() === rule.toLowerCase())) updateText('excludedModelsText', [...excludedModelRules, rule].join('\n')); setExcludedRuleInput(''); }}
              onRemove={(rule) => updateText('excludedModelsText', excludedModelRules.filter((r) => r.toLowerCase() !== rule.toLowerCase()).join('\n'))}
              removeTitle={(rule) => t('ui.phase3.excludedModelsRemove', { rule })} removeAria={(rule) => t('ui.phase3.excludedModelsRemove', { rule })} />
          ) : null}
          {modelError && !modelDiscoveryOpen ? <MessageNotice message={modelError} onDismiss={() => setModelError('')} /> : null}
        </div>

        <details className="provider-advanced-settings surface-sunken">
          <summary>{t('apiAccess.advanced')}</summary>
          <div className="provider-advanced-fields">
            <AdvancedSettingsGroup title={providerText('modelRules')}>
              <label><span>{t('apiAccess.field.prefix')}</span><input value={draft.prefix ?? ''} onChange={(e) => updateText('prefix', e.currentTarget.value)} placeholder={t('apiAccess.prefixPlaceholder')} /></label>
              {activeSection !== 'openai-compatibility' ? <label className="multiline-field"><span>{t('apiAccess.field.excludedModels')}</span><textarea value={draft.excludedModelsText ?? ''} onChange={(e) => updateText('excludedModelsText', e.currentTarget.value)} rows={3} placeholder={'model-old-*\nmodel-preview'} /></label> : null}
              {activeCategory === 'openai-compatibility' ? (
                <TagListInput className="thinking-level-config surface-sunken" title={t('apiAccess.thinking.title')} description={t('apiAccess.thinking.description')}
                  placeholder={t('apiAccess.thinking.placeholder')} addLabel={t('apiAccess.thinking.add')} emptyLabel={t('apiAccess.thinking.empty')}
                  items={draft.thinkingLevels ?? []} value={thinkingLevelInput} onChange={setThinkingLevelInput}
                  onAdd={() => { const level = thinkingLevelInput.trim().toLowerCase(); if (!level) return; setDraft((cur) => { const levels = cur.thinkingLevels ?? []; return levels.some((l) => l.toLowerCase() === level) ? cur : { ...cur, thinkingLevels: [...levels, level], thinkingLevelsEdited: true }; }); setThinkingLevelInput(''); }}
                  onRemove={(level) => setDraft((cur) => ({ ...cur, thinkingLevels: (cur.thinkingLevels ?? []).filter((l) => l !== level), thinkingLevelsEdited: true }))}
                  removeTitle={(level) => t('apiAccess.thinking.delete', { level })} removeAria={(level) => t('apiAccess.thinking.deleteAria', { level })} />
              ) : null}
            </AdvancedSettingsGroup>
            <AdvancedSettingsGroup title={providerText('connectionRouting')}>
              <label><span>{t('apiAccess.field.priority')}</span><input type="number" step="1" value={draft.priority} onChange={(e) => updateText('priority', e.currentTarget.value)} placeholder={t('common.optional')} /></label>
              {!def.openAi ? (
                <>
                  <label><span>{t('apiAccess.field.proxyUrl')}</span><input value={draft.proxyUrl ?? ''} onChange={(e) => updateText('proxyUrl', e.currentTarget.value)} placeholder="socks5://127.0.0.1:1080" /></label>
                  <label><span>{t('apiAccess.entries.weight')}</span><input type="number" step="1" max="1000000" value={draft.weight ?? ''} placeholder="1" onChange={(e) => { const weight = e.currentTarget.value; setDraft((cur) => ({ ...cur, weight })); }} /></label>
                </>
              ) : null}
            </AdvancedSettingsGroup>
            <AdvancedSettingsGroup title={providerText('requestBehavior')}>
              {!def.openAi ? <ProviderKeyTemplateFields section={activeSection} value={draft.templateFields ?? {}} inherited={{}} onChange={(templateFields) => setDraft((cur) => ({ ...cur, templateFields }))} /> : null}
              <ProviderGroupTemplateFields section={activeSection} includeErrors={def.openAi} value={draft.templateFields ?? {}} onChange={(templateFields) => setDraft((cur) => ({ ...cur, templateFields }))} />
              <label className="multiline-field">
                <span>{t('apiAccess.field.headers')}</span>
                <textarea value={draft.headersText ?? ''} onChange={(e) => updateText('headersText', e.currentTarget.value)} rows={3} placeholder={'X-Team: production\nAuthorization: Bearer ...'} />
                <small>{providerText('headersHint')}</small>
              </label>
              {!grouped && activeSection === 'claude-api-key' ? (
                <div className="provider-cloak-settings surface-dashed">
                  <label>
                    <span>{t('apiAccess.cloak.mode')}</span>
                    <Select value={draft.cloakMode ?? ''} onChange={(e) => updateText('cloakMode', e.currentTarget.value)}>
                      {([['', 'apiAccess.cloak.default'], ['auto', 'apiAccess.cloak.auto'], ['always', 'apiAccess.cloak.always'], ['never', 'apiAccess.cloak.never']] as const).map(([v, k]) => <option key={v} value={v}>{t(k)}</option>)}
                    </Select>
                  </label>
                  <label className="multiline-field"><span>{t('apiAccess.cloak.words')}</span><textarea value={draft.cloakSensitiveWordsText ?? ''} onChange={(e) => updateText('cloakSensitiveWordsText', e.currentTarget.value)} rows={3} placeholder={'internal-name\nworkspace-id'} /></label>
                  <div className="provider-advanced-toggle"><div><strong>{t('apiAccess.cloak.strict')}</strong><span>{t('apiAccess.cloak.strictDescription')}</span></div><Switch title={t('apiAccess.cloak.enableStrict')} checked={Boolean(draft.cloakStrictMode)} onChange={(e) => updateBool('cloakStrictMode', e.currentTarget.checked)} /></div>
                  <div className="provider-advanced-toggle">
                    <div><strong>{t('apiAccess.cloak.cacheUser')}</strong><span>{t('apiAccess.cloak.cacheUserDescription')}</span></div>
                    <Select aria-label={t('apiAccess.cloak.cacheUser')} value={draft.cloakCacheUserId == null ? '' : String(draft.cloakCacheUserId)} onChange={(e) => updateOptBool('cloakCacheUserId', e.currentTarget.value)}>
                      <option value="">{t('apiAccess.option.inherit')}</option><option value="true">{t('common.enabled')}</option><option value="false">{t('common.disabled')}</option>
                    </Select>
                  </div>
                </div>
              ) : null}
              {!grouped && (activeSection === 'codex-api-key' || activeSection === 'xai-api-key') ? <div className="provider-advanced-toggle"><div><strong>WebSocket</strong><span>{t('apiAccess.websocket.description')}</span></div><Switch title={t('apiAccess.websocket.enable')} checked={Boolean(draft.websockets)} onChange={(e) => updateBool('websockets', e.currentTarget.checked)} /></div> : null}
              <div className="provider-advanced-toggle">
                <div><strong>{t('apiAccess.cooling.title')}</strong><span>{t('apiAccess.cooling.description')}</span></div>
                <Select aria-label={t('apiAccess.cooling.title')} value={draft.disableCooling == null ? '' : String(draft.disableCooling)} onChange={(e) => updateOptBool('disableCooling', e.currentTarget.value)}>
                  <option value="">{t('apiAccess.option.inherit')}</option><option value="true">{t('apiAccess.cooling.disable')}</option><option value="false">{t('apiAccess.cooling.enable')}</option>
                </Select>
              </div>
            </AdvancedSettingsGroup>
          </div>
        </details>
        {formError ? <MessageNotice message={formError} onDismiss={() => setFormError('')} /> : null}
        <div className="config-dialog-actions two-actions">
          <button type="button" className="secondary-button" onClick={onClose} disabled={busy}>{t('common.cancel')}</button>
          <button type="submit" className="primary-button" disabled={busy}>{t(busy ? 'common.saving' : 'common.save')}</button>
        </div>
      </Dialog>

      {modelDiscoveryOpen ? (
        <Dialog className="model-discovery-dialog model-transfer-dialog" backdropClassName="model-discovery-backdrop" labelledBy="model-discovery-title" onClose={closeModelDiscovery} dismissOnBackdrop>
          <div className="model-discovery-header">
            <div><h2 id="model-discovery-title">{t('apiAccess.modelDialog.title')}</h2><span>{providerLabel(def)}</span></div>
            <button type="button" className="icon-button quiet" onClick={closeModelDiscovery} title={t('common.close')} aria-label={t('common.close')}><X size={18} aria-hidden="true" /></button>
          </div>
          <div className="model-transfer-summary">
            <span role="status">{t('apiAccess.modelDialog.summary', { found: upstreamModelNames?.size ?? 0, selected: selectedModels.length })}</span>
            <button type="button" className="secondary-button compact-button" onClick={() => void discoverModels()} disabled={modelLoading}><RefreshCw size={15} className={modelLoading ? 'spin' : ''} />{t('common.refresh')}</button>
          </div>
          {modelError ? <MessageNotice source="apiAccess.modelDialog.fetchFailed" message={modelError} onDismiss={() => setModelError('')} /> : !modelLoading && discoveredModels?.length === 0 ? <MessageNotice tone="info" message={{ key: 'apiAccess.error.noAvailableModels' }} /> : null}
          <div className="model-transfer-panels">
            <ModelSelectionPanel models={unselectedModels} selected={false} loading={modelLoading} upstreamModelNames={upstreamModelNames} onMove={moveDiscoveryModels} />
            <ModelSelectionPanel models={selectedModels} selected loading={modelLoading} upstreamModelNames={upstreamModelNames} onMove={moveDiscoveryModels} />
          </div>
          <div className="model-discovery-actions model-transfer-actions">
            {!selectedModels.length ? <span>{t('apiAccess.modelDialog.chooseOne')}</span> : null}
            <button type="button" className="secondary-button" onClick={closeModelDiscovery}>{t('common.cancel')}</button>
            <button type="button" className="primary-button" onClick={applyModelSelection} disabled={modelLoading || !selectedModels.length}>{t('apiAccess.modelDialog.apply', { count: selectedModels.length })}</button>
          </div>
        </Dialog>
      ) : null}
    </>
  );
}
