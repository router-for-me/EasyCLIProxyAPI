import type { PluginConfigField, PluginConfigObject, PluginListEntry } from './plugins';
import { isRecord } from './managementApi';

export type PluginDraftValue = string | boolean;
export interface PluginConfigDraft {
  enabled: boolean; priority: string; values: Record<string, PluginDraftValue>; errors: Record<string, string>;
  enabledTouched: boolean; priorityTouched: boolean; touchedFields: Record<string, boolean>;
}
type Translate = (key: string, options?: Record<string, unknown>) => string;
const hasOwn = (obj: object, key: string) => Object.prototype.hasOwnProperty.call(obj, key);
const isSafeIntText = (s: string) => /^-?\d+$/.test(s) && Number.isSafeInteger(Number(s));

export const normalizePluginConfigFieldType = (field: PluginConfigField): string => field.type.trim().toLowerCase();

const toDraftValue = (field: PluginConfigField, value: unknown): PluginDraftValue => {
  const type = normalizePluginConfigFieldType(field);
  if (type === 'boolean') return value === true;
  if (value === undefined || value === null) return '';
  if (type === 'array' || type === 'object') {
    try { return JSON.stringify(value, null, 2); } catch { return String(value); }
  }
  return String(value);
};

export function buildPluginConfigDraft(
  plugin: Pick<PluginListEntry, 'enabled' | 'configFields'>,
  currentConfig: PluginConfigObject,
): PluginConfigDraft {
  const values: PluginConfigDraft['values'] = Object.create(null);
  for (const field of plugin.configFields) {
    values[field.name] = toDraftValue(field, hasOwn(currentConfig, field.name) ? currentConfig[field.name] : undefined);
  }
  return {
    enabled: typeof currentConfig.enabled === 'boolean' ? currentConfig.enabled : plugin.enabled,
    priority: typeof currentConfig.priority === 'number' || typeof currentConfig.priority === 'string' ? String(currentConfig.priority) : '0',
    values, errors: Object.create(null), enabledTouched: false, priorityTouched: false, touchedFields: Object.create(null),
  };
}

export function buildPluginConfigPatch(
  draft: PluginConfigDraft, fields: PluginConfigField[], t: Translate,
): { patch: PluginConfigObject; errors: Record<string, string> } {
  const errors: Record<string, string> = Object.create(null);
  const patch: PluginConfigObject = Object.create(null);
  if (draft.enabledTouched) patch.enabled = draft.enabled;
  if (draft.priorityTouched) {
    const p = draft.priority.trim();
    if (!p) patch.priority = 0;
    else if (!isSafeIntText(p)) errors.priority = t('plugin_management.invalid_priority');
    else patch.priority = Number.parseInt(p, 10);
  }
  for (const field of fields) {
    if (field.name === 'enabled' || field.name === 'priority' || !hasOwn(draft.touchedFields, field.name) || draft.touchedFields[field.name] !== true) continue;
    const type = normalizePluginConfigFieldType(field);
    const val = draft.values[field.name];
    if (type === 'boolean') { patch[field.name] = val === true; continue; }
    const raw = typeof val === 'string' ? val : '';
    if (!['enum', 'number', 'integer', 'array', 'object'].includes(type)) { patch[field.name] = raw === '' ? null : raw; continue; }
    const text = raw.trim();
    if (!text) { patch[field.name] = null; continue; }
    if (type === 'enum') {
      if (field.enumValues.length && !field.enumValues.includes(text)) errors[field.name] = t('plugin_management.invalid_enum');
      else patch[field.name] = text;
    } else if (type === 'number') {
      const n = Number(text);
      if (!Number.isFinite(n)) errors[field.name] = t('plugin_management.invalid_number');
      else patch[field.name] = n;
    } else if (type === 'integer') {
      if (!isSafeIntText(text)) errors[field.name] = t('plugin_management.invalid_integer');
      else patch[field.name] = Number.parseInt(text, 10);
    } else {
      try {
        const parsed = JSON.parse(text);
        if (type === 'array' && !Array.isArray(parsed)) errors[field.name] = t('plugin_management.expected_array');
        else if (type === 'object' && !isRecord(parsed)) errors[field.name] = t('plugin_management.expected_object');
        else patch[field.name] = parsed;
      } catch { errors[field.name] = t('plugin_management.invalid_json'); }
    }
  }
  return { patch, errors };
}
