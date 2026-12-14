import { describe, expect, it } from 'bun:test';
import type { PluginStoreEntry } from '../src/services/plugins';
import { dedupePluginStoreEntries, pluginStoreIdentity } from '../src/services/pluginStoreDedupe';

const ECPA = 'ecpa-featured';
const entry = (over: Partial<PluginStoreEntry>): PluginStoreEntry => ({
  storeId: '', sourceId: 'official', sourceName: '', sourceUrl: '', id: 'x', name: '', description: '', author: '', version: '1.0.0',
  repository: '', installType: 'github-release', authRequired: false, authConfigured: false, platforms: [], logo: '', homepage: '',
  license: '', tags: [], locales: {}, installed: false, installedVersion: '', installedSourceId: '', installSourceStatus: '',
  path: '', configured: false, registered: false, enabled: false, effectiveEnabled: false, updateAvailable: false, ...over,
});
const ids = (list: PluginStoreEntry[]) => list.map(e => `${e.sourceId}:${e.id}`);

describe('dedupePluginStoreEntries', () => {
  it('collapses an old and a new installation ID that share a repository', () => {
    const repo = 'https://github.com/wangxiaoshuai136/cpa-plugin-qwork-oauth';
    const result = dedupePluginStoreEntries([
      entry({ sourceId: ECPA, id: 'qwenwork', repository: repo }),
      entry({ sourceId: 'official', id: 'qwork-oauth', repository: `${repo}.git` }),
    ]);
    expect(ids(result)).toEqual(['official:qwork-oauth']);
  });

  it('collapses the same ID listed by two sources', () => {
    const repo = 'https://github.com/wangxiaoshuai136/doujie-oauth';
    const result = dedupePluginStoreEntries([
      entry({ sourceId: 'official', id: 'doujie-oauth', repository: repo }),
      entry({ sourceId: ECPA, id: 'doujie-oauth', repository: repo }),
    ]);
    expect(ids(result)).toEqual(['official:doujie-oauth']);
  });

  it('prefers the installed copy over the official source', () => {
    const repo = 'https://github.com/wangxiaoshuai136/xiaoyi-oauth';
    const result = dedupePluginStoreEntries([
      entry({ sourceId: 'official', id: 'xiaoyiwork-oauth', repository: repo }),
      entry({ sourceId: ECPA, id: 'xiaoyiwork', repository: repo, installed: true, installSourceStatus: 'matched' }),
    ]);
    expect(ids(result)).toEqual([`${ECPA}:xiaoyiwork`]);
  });

  it('keeps first-appearance order and distinct plugins', () => {
    const result = dedupePluginStoreEntries([
      entry({ id: 'a', repository: 'https://github.com/o/a' }),
      entry({ id: 'b', repository: 'https://github.com/o/b' }),
      entry({ sourceId: ECPA, id: 'a-new', repository: 'https://github.com/o/a' }),
    ]);
    expect(ids(result)).toEqual(['official:a', 'official:b']);
  });

  it('keeps monorepo plugins that one source lists under different IDs', () => {
    const repo = 'https://github.com/o/monorepo';
    const result = dedupePluginStoreEntries([
      entry({ id: 'one', repository: repo }),
      entry({ id: 'two', repository: repo }),
      entry({ sourceId: ECPA, id: 'two', repository: repo }),
    ]);
    expect(ids(result)).toEqual(['official:one', 'official:two']);
  });

  it('falls back to the ID without a parsable repository', () => {
    expect(pluginStoreIdentity({ id: ' Foo ', repository: '' })).toBe('id:foo');
    const result = dedupePluginStoreEntries([entry({ id: 'foo' }), entry({ sourceId: ECPA, id: 'foo' }), entry({ id: 'bar' })]);
    expect(ids(result)).toEqual(['official:foo', 'official:bar']);
  });
});