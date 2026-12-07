import { invoke } from './platform';
import schemaSource from './deepSeekHarnessSchema.json';

export type HarnessProfile = Record<string, unknown>;
export type HarnessDraft = Record<string, string>;
export type HarnessField = { name: string; kind: string; group?: string; values?: string[]; apis?: string[]; default?: unknown; example?: unknown; min?: number; max?: number; exclusiveMin?: number };
export const harnessSchema = schemaSource as unknown as Record<string, HarnessField[]>;
export type HarnessContextDefault = { value: number; source: 'model' | 'provider' | 'default' };
export const harnessReasoningLevels = ['off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
export type HarnessEditorModel = { id: string; defaults: HarnessProfile; configuration: HarnessProfile };
export type HarnessEditorSnapshot = { revision: string; models: HarnessEditorModel[]; provider: HarnessProfile; baseUrl: string; defaultModel: string | null; configured: boolean };

export const isHarnessRecord = (value: unknown): value is HarnessProfile => typeof value === 'object' && value !== null && !Array.isArray(value);
const isPositiveInt = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v > 0;

export function harnessContextDefault(defaults: HarnessProfile, provider: HarnessDraft): HarnessContextDefault {
  if (isPositiveInt(defaults.contextWindow)) return { value: defaults.contextWindow, source: 'model' };
  const configured = Number(provider.defaultContextWindow);
  if (isPositiveInt(configured)) return { value: configured, source: 'provider' };
  return { value: harnessSchema.provider.find((f) => f.name === 'defaultContextWindow')!.default as number, source: 'default' };
}

export function harnessDraft(profile: HarnessProfile, group: string, prefix = ''): HarnessDraft {
  return Object.fromEntries(harnessSchema[group].flatMap((f) => {
    const val = profile[f.name];
    const key = `${prefix}${f.name}`;
    if (val === undefined) return [];
    if (f.group && isHarnessRecord(val)) return Object.entries(harnessDraft(val, f.group, `${key}.`));
    return [[key, ['string', 'enum'].includes(f.kind) ? String(val) : JSON.stringify(val)]];
  }));
}

export function updateHarnessDraft(draft: HarnessDraft, key: string, value: string): HarnessDraft {
  const next = { ...draft };
  if (!value.length) delete next[key]; else next[key] = value;
  return next;
}

const VALIDATORS: Record<string, (f: HarnessField, v: unknown) => boolean> = {
  integer: (f, v) => VALIDATORS.number(f, v) && Number.isInteger(v),
  number: (f, v) => typeof v === 'number' && Number.isFinite(v) && Math.abs(v) <= Number.MAX_SAFE_INTEGER
    && (f.min === undefined || v >= f.min) && (f.max === undefined || v <= f.max) && (f.exclusiveMin === undefined || v > f.exclusiveMin),
  enum: (f, v) => f.values!.includes(v as string),
  boolean: (_, v) => typeof v === 'boolean',
  strings: (f, v) => Array.isArray(v) && (v.length > 0 || f.name === 'input') && new Set(v).size === v.length
    && v.every((s) => typeof s === 'string' && s.trim() && (f.kind !== 'modalities' || s === 'text' || s === 'image')),
  modalities: (f, v) => VALIDATORS.strings(f, v),
  reasoning: (_, v) => v === false || (isHarnessRecord(v) && Object.keys(v).some((l) => l !== 'off')
    && Object.entries(v).every(([l, w]) => harnessReasoningLevels.includes(l) && ((l === 'off' && w === null) || (typeof w === 'string' && w.trim())))),
  headers: (_, v) => isHarnessRecord(v) && Object.entries(v).every(([k, s]) =>
    /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(k) && typeof s === 'string' && [...s].every((c) => c.charCodeAt(0) <= 255) && !/[\r\n\0]/.test(s)),
  kwargs: (_, v) => isHarnessRecord(v) && Object.values(v).every((x) => !Array.isArray(x)
    && (!isHarnessRecord(x) || (Object.keys(x).every((k) => k === '$var' || k === 'omitWhenOff')
      && ['thinking.enabled', 'thinking.effort', 'thinking.budget'].includes(x.$var as string)
      && (x.omitWhenOff === undefined || typeof x.omitWhenOff === 'boolean')))),
};

export function parseHarnessDraft(draft: HarnessDraft, group: string, api: string, prefix = ''): HarnessProfile {
  const profile: HarnessProfile = {};
  for (const field of harnessSchema[group]) {
    const key = `${prefix}${field.name}`;
    if (field.group) {
      const nested = parseHarnessDraft(draft, field.group, api, `${key}.`);
      if (Object.keys(nested).length) profile[field.name] = nested;
      continue;
    }
    if (!Object.prototype.hasOwnProperty.call(draft, key) || !draft[key].trim()) continue;
    let value: unknown;
    try { value = ['string', 'enum'].includes(field.kind) ? draft[key].trim() : JSON.parse(draft[key]); }
    catch { throw new Error(`${key}: JSON`); }
    if (field.apis && !field.apis.includes(api)) throw new Error(`${key}: ${api}`);
    if (VALIDATORS[field.kind] && !VALIDATORS[field.kind](field, value)) throw new Error(key);
    profile[field.name] = value;
  }
  if (group === 'retryPolicy' && Object.keys(profile).length && profile.mode === undefined) profile.mode = 'normal';
  if (group === 'backoff' && Number(profile.initialDelayMs ?? 500) > Number(profile.maxDelayMs ?? 10000)) throw new Error(`${prefix}initialDelayMs > maxDelayMs`);
  return profile;
}

export const sameHarnessDraft = (a: HarnessDraft, b: HarnessDraft): boolean =>
  Object.keys(a).length === Object.keys(b).length && Object.keys(a).every((k) => a[k] === b[k]);

export const getDeepSeekHarnessModelCatalogEditor = (): Promise<HarnessEditorSnapshot> => invoke('get_deepseek_harness_model_catalog_editor');
export const saveDeepSeekHarnessModelCatalogEditor = (args: {
  request: { revision: string; provider: HarnessProfile; models: { configuration: HarnessProfile; id: string; defaults: HarnessProfile }[] };
}): Promise<HarnessEditorSnapshot> => invoke('save_deepseek_harness_model_catalog_editor', args);
