import { describe, expect, it } from 'bun:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { PluginLogo, resetPluginLogoCacheForTest, resolvePluginLogoStatus } from '../src/components/ProviderLogo';
import { findPluginLogo, resolveProviderIcon, safePluginLogoUrl } from '../src/services/pluginLogos';
import type { PluginListEntry } from '../src/services/plugins';

const builtIn = { gemini: 'gemini.svg', codex: 'codex.svg' };

function plugin(id: string, overrides: Partial<PluginListEntry> = {}): PluginListEntry {
  return {
    id, path: `${id}.so`, configured: true, registered: true, enabled: true, effectiveEnabled: true,
    supportsOAuth: true, oauthProvider: id, supportsQuota: true, quotaProvider: id, logo: '',
    configFields: [], menus: [], metadata: null, ...overrides,
  };
}

describe('plugin provider logos', () => {
  it('uses the plugin logo for a plugin provider', () => {
    const plugins = [plugin('spx-cursor', { oauthProvider: 'cursor', quotaProvider: 'cursor', logo: 'https://example.com/cursor.png' })];
    const logo = findPluginLogo(plugins, 'cursor');
    expect(resolveProviderIcon('cursor', builtIn, logo)).toEqual({ kind: 'plugin', src: 'https://example.com/cursor.png' });
    expect(findPluginLogo(plugins, 'other', 'spx-cursor')).toBe('https://example.com/cursor.png');
  });

  it('falls back to metadata logo and to the generic icon without a logo', () => {
    const withMeta = plugin('a', { metadata: { name: 'A', version: '', author: '', githubRepository: '', logo: 'http://example.com/a.svg', configFields: [] } });
    expect(findPluginLogo([withMeta], 'a')).toBe('http://example.com/a.svg');
    expect(resolveProviderIcon('a', builtIn, findPluginLogo([plugin('a')], 'a'))).toEqual({ kind: 'generic' });
  });

  it('never falls back to the Gemini icon for an unknown provider', () => {
    const icon = resolveProviderIcon('cursor', builtIn);
    expect(icon).toEqual({ kind: 'generic' });
    expect(resolveProviderIcon('toString', builtIn)).toEqual({ kind: 'generic' });
    expect(resolveProviderIcon('gemini', builtIn)).toEqual({ kind: 'builtin', src: 'gemini.svg' });
  });

  it('accepts only http(s) logo URLs', () => {
    for (const bad of ['javascript:alert(1)', 'data:image/svg+xml;base64,AAAA', 'file:///etc/passwd', '//example.com/x.png', 'not a url', '', undefined, 3]) {
      expect(safePluginLogoUrl(bad)).toBe('');
    }
    expect(resolveProviderIcon('x', builtIn, 'javascript:alert(1)')).toEqual({ kind: 'generic' });
    expect(safePluginLogoUrl(' https://example.com/l.png ')).toBe('https://example.com/l.png');
  });

  it('keeps loaded logos visible across reloadKey bumps and retries only failed logos', () => {
    const url = 'https://example.com/xiaoyi.png';
    const other = 'https://example.com/other.png';
    const emptyCache = new Set<string>();
    const warmCache = new Set<string>([url]);

    expect(resolvePluginLogoStatus('', 0, { src: '', reloadKey: 0, status: 'loading' }, emptyCache)).toBe('failed');
    expect(resolvePluginLogoStatus(url, 0, { src: url, reloadKey: 0, status: 'loaded' }, emptyCache)).toBe('loaded');
    // Refreshing the list must not hide an already-loaded logo.
    expect(resolvePluginLogoStatus(url, 1, { src: url, reloadKey: 0, status: 'loaded' }, emptyCache)).toBe('loaded');
    // Refreshing retries a transiently failed logo.
    expect(resolvePluginLogoStatus(url, 1, { src: url, reloadKey: 0, status: 'failed' }, emptyCache)).toBe('loading');
    // Switching URL resets state immediately without needing a post-mount useEffect reset.
    expect(resolvePluginLogoStatus(other, 0, { src: url, reloadKey: 0, status: 'loaded' }, warmCache)).toBe('loading');
    // Previously loaded URLs render immediately as loaded on remount.
    expect(resolvePluginLogoStatus(url, 0, { src: '', reloadKey: 0, status: 'loading' }, warmCache)).toBe('loaded');
  });

  it('renders PluginLogo cleanly without resetting loaded state in useEffect', () => {
    resetPluginLogoCacheForTest();
    const withLogo = renderToStaticMarkup(createElement(PluginLogo, { src: 'https://example.com/logo.png', size: 23, className: 'plugin-logo' }));
    expect(withLogo).toContain('<img');
    expect(withLogo).toContain('src="https://example.com/logo.png"');

    const withoutLogo = renderToStaticMarkup(createElement(PluginLogo, { src: '', size: 23, className: 'plugin-logo' }));
    expect(withoutLogo).not.toContain('<img');
    expect(withoutLogo).toContain('<svg');

    const source = readFileSync(join(import.meta.dir, '..', 'src/components/ProviderLogo.tsx'), 'utf8');
    expect(source).toContain('img.complete && img.naturalWidth > 0');
    expect(source).not.toMatch(/setLoaded\(\s*false\s*\)/);
  });
});
