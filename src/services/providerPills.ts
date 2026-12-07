import { normalizeOAuthProvider } from './authFiles';
import { readString } from './managementApi';
import type { AuthFile } from './quotaService';

export const providerPillKey = (file: AuthFile): string =>
  normalizeOAuthProvider(readString(file, 'provider', 'type', 'account_type'));

const BUILTIN_LABELS: Record<string, string> = {
  antigravity: 'Antigravity', claude: 'Claude', codex: 'Codex', copilot: 'GitHub Copilot',
  devin: 'Devin', kimi: 'Kimi', meta: 'Muse (Meta)', xai: 'xAI', zai: 'z.ai',
};

export const providerPillLabel = (key: string): string => {
  const value = key.trim().toLowerCase();
  return !value ? '' : BUILTIN_LABELS[value] ?? value.charAt(0).toUpperCase() + value.slice(1);
};

export type ProviderPillGroup = { key: string; label: string; count: number; pluginHint?: string };

export function buildProviderPills(files: readonly AuthFile[], keyOf: (file: AuthFile) => string = providerPillKey): ProviderPillGroup[] {
  const groups = new Map<string, ProviderPillGroup>();
  for (const file of files) {
    const key = keyOf(file);
    if (!key) continue;
    const existing = groups.get(key);
    if (existing) existing.count += 1;
    else groups.set(key, { key, label: providerPillLabel(key), count: 1, pluginHint: readString(file, 'quota_plugin_id', 'quotaPluginId') || undefined });
  }
  return [...groups.values()].sort((a, b) => a.label.localeCompare(b.label));
}
