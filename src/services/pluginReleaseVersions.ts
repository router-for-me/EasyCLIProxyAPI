import { buildRepositoryURL, getPluginRepositorySlug } from './pluginResources';
import { invoke } from './platform';
import type { PluginStoreResponse } from './plugins';
import { compareSemanticVersions } from './semanticVersion';

export const supportsPluginVersionSelection = (installType: string): boolean => installType.trim().toLowerCase() === 'github-release';
export const isValidManualReleaseTag = (value: string): boolean => /^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/.test(value.trim());

export function getGitHubRepositorySlug(repository: string): string {
  const normalized = repository.trim().replace(/^github\.com\//i, '');
  const value = buildRepositoryURL(normalized);
  if (!value) return '';
  const host = new URL(value).hostname.toLowerCase();
  return host === 'github.com' || host === 'www.github.com' ? getPluginRepositorySlug(normalized) : '';
}

export const buildGitHubReleasesPageURL = (repository: string): string => {
  const slug = getGitHubRepositorySlug(repository);
  return slug ? `https://github.com/${slug}/releases` : '';
};

export function isNewerPluginRelease(installed: string, latest: string): boolean {
  const cur = installed.trim().replace(/^[vV]/, '');
  const next = latest.trim().replace(/^[vV]/, '');
  if (!cur || !next || cur === next) return false;
  const sem = compareSemanticVersions(next, cur);
  if (sem !== null) return sem > 0;
  if (!/^\d+(\.\d+)*$/.test(cur) || !/^\d+(\.\d+)*$/.test(next)) return true;
  const a = cur.split('.').map(Number);
  const b = next.split('.').map(Number);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) < (b[i] ?? 0);
  }
  return false;
}

const isMatchedSource = (status: string) => status === 'matched' || status === 'assumed';

export async function refreshPluginReleaseVersions(store: PluginStoreResponse): Promise<PluginStoreResponse> {
  const repositories = [...new Set(store.plugins
    .filter(e => supportsPluginVersionSelection(e.installType) && !e.authRequired)
    .map(e => getGitHubRepositorySlug(e.repository)).filter(Boolean))];
  if (!repositories.length) return store;
  const releases = await invoke<{ repository: string; version?: string | null; error?: string | null }[]>('get_plugin_latest_releases', { repositories });
  const versions = new Map(releases.flatMap(r => r.version ? [[r.repository, r.version] as const] : []));
  const sourceErrors = [...store.sourceErrors, ...releases.flatMap(r => {
    if (!r.error) return [];
    const e = store.plugins.find(item => getGitHubRepositorySlug(item.repository) === r.repository);
    return [{ sourceId: e?.sourceId ?? '', sourceName: e?.name || e?.id || r.repository, sourceUrl: e?.sourceUrl ?? '', message: r.error }];
  })];
  const plugins = store.plugins.map(e => {
    if (!supportsPluginVersionSelection(e.installType) || e.authRequired) return e;
    const version = versions.get(getGitHubRepositorySlug(e.repository));
    return version ? { ...e, version, updateAvailable: e.installed && isMatchedSource(e.installSourceStatus) && isNewerPluginRelease(e.installedVersion, version) } : e;
  });
  return { ...store, plugins, sourceErrors };
}

export function filterInstalledStorePlugins(
  store: PluginStoreResponse,
  installedPlugins: { id: string; metadata?: { version?: string } | null }[],
): PluginStoreResponse {
  const installedVersions = new Map(installedPlugins.map(p => [p.id, p.metadata?.version?.trim() ?? '']));
  return {
    ...store,
    plugins: store.plugins
      .filter(e => installedVersions.has(e.id) && e.installed && isMatchedSource(e.installSourceStatus))
      .map(e => {
        const installedVersion = e.installedVersion || installedVersions.get(e.id) || '';
        return installedVersion === e.installedVersion ? e : {
          ...e, installedVersion,
          updateAvailable: e.updateAvailable || (Boolean(e.version) && isNewerPluginRelease(installedVersion, e.version)),
        };
      }),
  };
}
