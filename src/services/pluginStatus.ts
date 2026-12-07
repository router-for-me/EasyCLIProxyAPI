import type { PluginListEntry } from './plugins';

type PluginPresence = Pick<PluginListEntry, 'path' | 'registered'>;
type PluginRuntime = PluginPresence & Pick<PluginListEntry, 'enabled' | 'effectiveEnabled'>;

export const isPluginInstalled = (plugin: PluginPresence): boolean => Boolean(plugin.path.trim()) || plugin.registered;

export function getPluginStatus(plugin: PluginRuntime, pluginsEnabled: boolean) {
  if (!isPluginInstalled(plugin)) return 'missingFile';
  if (!pluginsEnabled) return 'globalDisabled';
  if (!plugin.enabled) return 'inactive';
  return plugin.effectiveEnabled ? 'active' : 'notLoaded';
}
