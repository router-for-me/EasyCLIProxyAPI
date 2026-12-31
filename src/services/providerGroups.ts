import { isRecord, readString } from './managementApi';
import { normalizeProviderModels } from './providerModels';

export type ProviderKeyDraft = { id: string; value: Record<string, unknown>; text?: Record<string, string> };

const hasOwn = (obj: Record<string, unknown>, key: string) => Object.prototype.hasOwnProperty.call(obj, key);

export function deepEqual(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (Array.isArray(left) && Array.isArray(right)) {
    return left.length === right.length && left.every((item, i) => deepEqual(item, right[i]));
  }
  if (!isRecord(left) || !isRecord(right)) return false;
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length && keys.every((k) => hasOwn(right, k) && deepEqual(left[k], right[k]));
}

export const providerGroupKeys = (group: Record<string, unknown>): Record<string, unknown>[] =>
  Array.isArray(group.keys) ? group.keys.filter(isRecord) : [];

let nextProviderKeyId = 0;
export const providerKeyDraft = (value: Record<string, unknown> = {}): ProviderKeyDraft => ({
  id: `provider-key-${++nextProviderKeyId}`,
  value: structuredClone(value),
});

export function cleanProviderGroup(group: Record<string, unknown>): Record<string, unknown> {
  const clean = normalizeProviderModels(group);
  for (const field of ['auth-index', 'authIndex', 'auth_index', 'test-model', 'testModel']) delete clean[field];
  if (Array.isArray(clean.keys)) clean.keys = clean.keys.filter(isRecord).map(cleanProviderGroup);
  return clean;
}

const sortKeys = (value: unknown): unknown =>
  Array.isArray(value)
    ? value.map(sortKeys)
    : isRecord(value)
      ? Object.fromEntries(Object.keys(value).sort().map((k) => [k, sortKeys(value[k])]))
      : value;

export const providerGroupIdentity = (group: Record<string, unknown>): string =>
  JSON.stringify(sortKeys(cleanProviderGroup(group)));

export function effectiveProviderKey(group: Record<string, unknown>, key: Record<string, unknown>) {
  const { keys: _keys, ...shared } = group;
  return { ...shared, ...Object.fromEntries(Object.entries(key).filter(([, v]) => v !== null)) };
}

export const providerKeyIsDisabled = (group: Record<string, unknown>, key: Record<string, unknown>) => {
  const eff = effectiveProviderKey(group, key);
  return (
    group.disabled === true ||
    eff.disabled === true ||
    (Array.isArray(eff['excluded-models']) && eff['excluded-models'].some((item) => String(item).trim() === '*'))
  );
};

export function providerGroupStatus(group: Record<string, unknown>): 'enabled' | 'partial' | 'disabled' {
  const keys = providerGroupKeys(group);
  if (!keys.length) return group.disabled === true ? 'disabled' : 'enabled';
  const active = keys.filter((k) => !providerKeyIsDisabled(group, k)).length;
  return active === 0 ? 'disabled' : active === keys.length ? 'enabled' : 'partial';
}

export const providerKeyOverrides = (key: Record<string, unknown>): string[] =>
  Object.keys(key).filter((f) => !['api-key', 'auth-index', 'authIndex', 'auth_index', 'weight'].includes(f) && key[f] != null);

const invalidNumberField = (record: Record<string, unknown>): string | null => {
  for (const field of ['priority', 'weight', 'request-retry']) {
    const val = record[field];
    if (val == null) continue;
    if (typeof val !== 'number' || !Number.isSafeInteger(val) || (field === 'weight' && val > 1_000_000)) return field;
  }
  return null;
};

export function validateProviderGroupKeys(keys: ProviderKeyDraft[]): string | null {
  for (const { value } of keys) {
    if (!readString(value, 'api-key').trim()) return 'key';
    if (Array.isArray(value.models) && value.models.some((m) => !isRecord(m) || !readString(m, 'name').trim())) return 'models';
    const numErr = invalidNumberField(value);
    if (numErr) return numErr;
  }
  return null;
}

export function validateProviderTemplateRecord(value: Record<string, unknown>, path = ''): string | null {
  const at = (field: string) => (path ? `${path}.${field}` : field);
  const numErr = invalidNumberField(value);
  if (numErr) return at(numErr);

  const rules = value['request-scoped-errors'];
  if (rules != null) {
    if (!Array.isArray(rules)) return at('request-scoped-errors');
    for (const [i, rule] of rules.entries()) {
      const rp = at(`request-scoped-errors[${i + 1}]`);
      if (!isRecord(rule) || !Number.isSafeInteger(rule.status) || Number(rule.status) < 100 || Number(rule.status) > 599) return `${rp}.status`;
      if (!['stop', 'stop-and-cooldown', 'continue', 'continue-and-cooldown'].includes(String(rule.action))) return `${rp}.action`;
      for (const f of ['match', 'match-regexr']) {
        if (rule[f] != null && (!Array.isArray(rule[f]) || rule[f].some((p: unknown) => typeof p !== 'string'))) return `${rp}.${f}`;
      }
    }
  }
  if (Array.isArray(value.models)) {
    for (const [i, model] of value.models.entries()) {
      const mp = at(`models[${i + 1}]`);
      if (!isRecord(model) || !readString(model, 'name').trim()) return `${mp}.name`;
      if (model['max-context-length'] != null && (!Number.isSafeInteger(model['max-context-length']) || Number(model['max-context-length']) < 0)) return `${mp}.max-context-length`;
      for (const f of ['input-modalities', 'output-modalities']) {
        if (model[f] != null && (!Array.isArray(model[f]) || model[f].some((it: unknown) => typeof it !== 'string' || !it.trim()))) return `${mp}.${f}`;
      }
      if (model.thinking != null) {
        if (!isRecord(model.thinking)) return `${mp}.thinking`;
        const th = model.thinking;
        for (const f of ['min', 'max']) if (th[f] != null && (!Number.isSafeInteger(th[f]) || Number(th[f]) < 0)) return `${mp}.thinking.${f}`;
        if (typeof th.min === 'number' && typeof th.max === 'number' && th.min > th.max) return `${mp}.thinking.max`;
        if (th.levels != null && (!Array.isArray(th.levels) || th.levels.some((it: unknown) => typeof it !== 'string' || !it.trim()))) return `${mp}.thinking.levels`;
      }
    }
  }
  if (Array.isArray(value.keys)) {
    for (const [i, key] of value.keys.entries()) {
      if (!isRecord(key)) return at(`keys[${i + 1}]`);
      const err = validateProviderTemplateRecord(key, at(`keys[${i + 1}]`));
      if (err) return err;
    }
  }
  return null;
}

export function appendNativeProviderGroup(groups: Record<string, unknown>[], group: Record<string, unknown>): Record<string, unknown>[] {
  const base = readString(group, 'name').trim() || 'provider';
  let name = base;
  let suffix = 2;
  const names = new Set(groups.map((item) => readString(item, 'name')));
  while (names.has(name)) name = `${base} (${suffix++})`;
  return [...groups.map(cleanProviderGroup), cleanProviderGroup({ ...group, name })];
}

export function serializeProviderKey(draft: ProviderKeyDraft): Record<string, unknown> {
  const value = cleanProviderGroup(draft.value);
  const splitLines = (text: string) => text.split(/[\n,]/).map((l) => l.trim()).filter(Boolean);
  for (const [field, text] of Object.entries(draft.text ?? {})) {
    if (field === 'cloak-words') value.cloak = { ...(isRecord(value.cloak) ? value.cloak : {}), 'sensitive-words': splitLines(text) };
    if (field === 'excluded-models') value[field] = splitLines(text);
    if (field === 'headers') {
      const headers: Record<string, string> = {};
      for (const line of text.split('\n').filter((l) => l.trim())) {
        const colon = line.indexOf(':');
        if (colon <= 0 || !/^[!#$%&'*+.^_`|~\w-]+$/.test(line.slice(0, colon).trim())) throw new Error('Invalid key header');
        headers[line.slice(0, colon).trim()] = line.slice(colon + 1).trim();
      }
      value[field] = headers;
    }
  }
  value['api-key'] = readString(value, 'api-key').trim();
  return value;
}
