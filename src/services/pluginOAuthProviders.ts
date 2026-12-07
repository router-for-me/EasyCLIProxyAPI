import type { PluginListEntry } from './plugins';

const VALID_PROVIDER = /^[a-z0-9-]+$/;

/** OAuth providers are declared by the running plugins, independently of their IDs or menus. */
export function collectPluginOAuthProviders(
  plugins: PluginListEntry[],
  builtInProviderIds: readonly string[] = [],
): PluginListEntry[] {
  const seen = new Set(builtInProviderIds);
  const result: PluginListEntry[] = [];
  const accept = (id: string | undefined): id is string => Boolean(id && VALID_PROVIDER.test(id) && !seen.has(id) && seen.add(id));
  for (const plugin of plugins) {
    if (!plugin.effectiveEnabled || !plugin.supportsOAuth) continue;
    if (plugin.oauthProviderEntries?.length) {
      for (const e of plugin.oauthProviderEntries) {
        if (!accept(e.identifier)) continue;
        result.push({
          ...plugin, oauthProvider: e.identifier, logo: e.logo || plugin.logo,
          metadata: {
            name: e.name || plugin.metadata?.name || plugin.id, version: plugin.metadata?.version ?? '',
            author: plugin.metadata?.author ?? '', githubRepository: plugin.metadata?.githubRepository ?? '',
            logo: e.logo || plugin.metadata?.logo || plugin.logo, configFields: plugin.metadata?.configFields ?? plugin.configFields,
          },
        });
      }
    } else if (plugin.oauthProviders?.length) {
      for (const id of plugin.oauthProviders) if (accept(id)) result.push({ ...plugin, oauthProvider: id });
    } else if (accept(plugin.oauthProvider)) {
      result.push(plugin);
    }
  }
  return result;
}
