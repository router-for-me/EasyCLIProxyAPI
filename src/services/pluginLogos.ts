import type { PluginListEntry } from './plugins';

/** Only plain http(s) URLs may be loaded as remote plugin logos. */
export function safePluginLogoUrl(value: unknown): string {
  if (typeof value !== 'string') return '';
  const text = value.trim();
  if (!text) return '';
  try {
    const url = new URL(text);
    return url.protocol === 'https:' || url.protocol === 'http:' ? url.href : '';
  } catch { return ''; }
}

const norm = (v: string | undefined) => (v ?? '').trim().toLowerCase().replace(/_/g, '-');

export function findPluginLogo(plugins: readonly PluginListEntry[], provider: string, pluginId = ''): string {
  const target = norm(provider);
  const owner = norm(pluginId);
  const plugin = (owner && plugins.find(e => norm(e.id) === owner))
    || (target && plugins.find(e => norm(e.oauthProvider) === target
      || e.oauthProviders?.some(p => norm(p) === target)
      || e.oauthProviderEntries?.some(o => norm(o.identifier) === target)
      || norm(e.quotaProvider) === target || norm(e.id) === target));
  return plugin ? safePluginLogoUrl(plugin.logo || plugin.metadata?.logo) : '';
}

export type ProviderIcon = { kind: 'builtin'; src: string } | { kind: 'plugin'; src: string } | { kind: 'generic' };

export function resolveProviderIcon(
  provider: string, builtInIcons: Readonly<Record<string, string>>, pluginLogo = '',
): ProviderIcon {
  const builtin = Object.prototype.hasOwnProperty.call(builtInIcons, provider) ? builtInIcons[provider] : '';
  if (builtin) return { kind: 'builtin', src: builtin };
  const src = safePluginLogoUrl(pluginLogo);
  return src ? { kind: 'plugin', src } : { kind: 'generic' };
}
