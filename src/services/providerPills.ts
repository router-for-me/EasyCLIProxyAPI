import { normalizeOAuthProvider } from './authFiles';
import { readString } from './managementApi';
import type { AuthFile } from './quotaService';

/** Provider key behind a filter tab; plugin credentials keep their own key so every plugin gets its own tab. */
export const providerPillKey = (file: AuthFile): string =>
  normalizeOAuthProvider(readString(file, 'provider', 'type', 'account_type'));

const builtinLabels: Record<string, string> = {
  antigravity: 'Antigravity',
  claude: 'Claude',
  codex: 'Codex',
  copilot: 'GitHub Copilot',
  devin: 'Devin',
  kimi: 'Kimi',
  meta: 'Muse (Meta)',
  xai: 'xAI',
  zai: 'z.ai',
};

/** Display label of a provider key; plugin providers fall back to a capitalized key. */
export const providerPillLabel = (key: string): string => {
  const value = key.trim().toLowerCase();
  if (!value) return '';
  return builtinLabels[value] ?? value.charAt(0).toUpperCase() + value.slice(1);
};

export type ProviderPillGroup = {
  key: string;
  label: string;
  count: number;
  /** Plugin that owns the credential, used to resolve its logo. */
  pluginHint?: string;
};

/** Groups credentials by provider key so every plugin gets its own filter tab. */
export const buildProviderPills = (
  files: readonly AuthFile[],
  keyOf: (file: AuthFile) => string = providerPillKey,
): ProviderPillGroup[] => {
  const groups = new Map<string, ProviderPillGroup>();
  files.forEach((file) => {
    const key = keyOf(file);
    if (!key) return;
    const existing = groups.get(key);
    if (existing) {
      existing.count += 1;
      return;
    }
    groups.set(key, {
      key,
      label: providerPillLabel(key),
      count: 1,
      pluginHint: readString(file, 'quota_plugin_id', 'quotaPluginId') || undefined,
    });
  });
  return [...groups.values()].sort((left, right) => left.label.localeCompare(right.label));
};
