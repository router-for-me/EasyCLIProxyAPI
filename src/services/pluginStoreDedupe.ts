import { getPluginRepositorySlug, isDefaultPluginStoreSource } from './pluginResources';
import type { PluginStoreEntry } from './plugins';
import { ECPA_REGISTRY_URL } from './ecpaPlugins';

const normalizeSourceUrl = (url: string): string => url.trim().replace(/\/+$/, '').toLowerCase();

/**
 * The ECPA featured registry is registered as a store source automatically and has
 * its own tab. Its entries must not leak into the plugin store tab, where they show
 * up next to the official cards (often under outdated IDs).
 */
export const isEcpaFeaturedSource = (entry: Pick<PluginStoreEntry, 'sourceUrl'>): boolean =>
  normalizeSourceUrl(entry.sourceUrl ?? '') === normalizeSourceUrl(ECPA_REGISTRY_URL);

/** Entries for the plugin store tab: ECPA featured entries removed, one card per plugin. */
export const pluginStoreTabEntries = (entries: PluginStoreEntry[]): PluginStoreEntry[] =>
  dedupePluginStoreEntries(entries.filter(entry => !isEcpaFeaturedSource(entry)));

const safeRepositorySlug = (repository: string): string => {
  try { return getPluginRepositorySlug(repository); } catch { return ''; }
};

/**
 * Stable identity of a store entry. Several sources can list the same plugin,
 * and after an installation-ID migration one repository can appear under an
 * old and a new ID, so the repository wins over the ID. Entries without a
 * parsable repository fall back to their ID.
 */
export function pluginStoreIdentity(entry: Pick<PluginStoreEntry, 'id' | 'repository'>): string {
  const slug = safeRepositorySlug(entry.repository ?? '');
  return slug ? `repo:${slug.toLowerCase()}` : `id:${entry.id.trim().toLowerCase()}`;
}

const preference = (entry: PluginStoreEntry): number => {
  if (entry.installed && ['matched', 'assumed'].includes(entry.installSourceStatus)) return 0;
  if (entry.installed) return 1;
  return isDefaultPluginStoreSource(entry) ? 2 : 3;
};

/**
 * Keeps one card per plugin across store sources: the installed copy first,
 * then the official source, then the first listed. Order follows first
 * appearance. A source that lists several IDs for one repository ships
 * several plugins from a monorepo, so those stay separate (keyed by ID).
 */
export function dedupePluginStoreEntries(entries: PluginStoreEntry[]): PluginStoreEntry[] {
  const sharedRepositories = new Set<string>();
  const firstIdBySource = new Map<string, string>();
  for (const entry of entries) {
    const identity = pluginStoreIdentity(entry);
    if (!identity.startsWith('repo:')) continue;
    const scope = `${entry.sourceId}|${identity}`;
    const previous = firstIdBySource.get(scope);
    if (previous === undefined) firstIdBySource.set(scope, entry.id);
    else if (previous !== entry.id) sharedRepositories.add(identity);
  }
  const groups = new Map<string, PluginStoreEntry>();
  for (const entry of entries) {
    const identity = pluginStoreIdentity(entry);
    const key = sharedRepositories.has(identity) ? `id:${entry.id.trim().toLowerCase()}` : identity;
    const current = groups.get(key);
    if (!current || preference(entry) < preference(current)) groups.set(key, entry);
  }
  return [...groups.values()];
}