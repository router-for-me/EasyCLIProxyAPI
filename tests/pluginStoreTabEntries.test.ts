import { describe, expect, it } from 'bun:test';
import type { PluginStoreEntry } from '../src/services/plugins';
import { ECPA_REGISTRY_URL } from '../src/services/ecpaPlugins';
import { isEcpaFeaturedSource, pluginStoreTabEntries } from '../src/services/pluginStoreDedupe';

const OFFICIAL_URL = 'https://raw.githubusercontent.com/router-for-me/CLIProxyAPI-Plugins-Store/main/registry.json';
const entry = (o: Partial<PluginStoreEntry>): PluginStoreEntry => ({
  storeId: '', sourceId: 'official', sourceName: 'Official', sourceUrl: OFFICIAL_URL, id: 'x', name: 'x', description: '', author: '',
  version: '1.0.0', repository: '', tags: [], installed: false, updateAvailable: false, installSourceStatus: '', ...o,
} as PluginStoreEntry);

describe('pluginStoreTabEntries', () => {
  it('drops ECPA featured entries so old IDs do not sit next to official cards', () => {
    const out = pluginStoreTabEntries([
      entry({ id: 'qwork-oauth', repository: 'https://github.com/a/cpa-plugin-qwork-oauth', installed: true }),
      entry({ id: 'qwenwork', sourceId: 'source-fb90eb355bea', sourceUrl: ECPA_REGISTRY_URL, repository: 'https://github.com/a/cpa-plugin-qwork-oauth' }),
      entry({ id: 'step2api', sourceId: 'source-fb90eb355bea', sourceUrl: ECPA_REGISTRY_URL, repository: 'https://github.com/b/cpa-plugin-step2api' }),
      entry({ id: 'step-studio-oauth', repository: 'https://github.com/b/cpa-plugin-step2api' }),
    ]);
    expect(out.map(e => e.id)).toEqual(['qwork-oauth', 'step-studio-oauth']);
  });
  it('keeps user-added sources and still dedupes them against official', () => {
    const out = pluginStoreTabEntries([
      entry({ id: 'a', repository: 'https://github.com/x/a' }),
      entry({ id: 'a-old', sourceId: 'source-1', sourceUrl: 'https://example.com/registry.json', repository: 'https://github.com/x/a' }),
      entry({ id: 'b', sourceId: 'source-1', sourceUrl: 'https://example.com/registry.json', repository: 'https://github.com/x/b' }),
    ]);
    expect(out.map(e => e.id)).toEqual(['a', 'b']);
  });
  it('matches the ECPA URL regardless of case and trailing slash', () => {
    expect(isEcpaFeaturedSource({ sourceUrl: ECPA_REGISTRY_URL.toUpperCase() + '/' })).toBe(true);
    expect(isEcpaFeaturedSource({ sourceUrl: OFFICIAL_URL })).toBe(false);
  });
});