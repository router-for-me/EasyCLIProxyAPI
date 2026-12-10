import { afterEach, beforeEach, describe, expect, it } from 'bun:test';
import {
  fetchCloudSponsors,
  readCachedSponsors,
  resolveSponsorApiEndpoint,
} from '../src/services/sponsors';

class MemoryStorage {
  private map = new Map<string, string>();
  getItem(key: string): string | null {
    return this.map.has(key) ? this.map.get(key)! : null;
  }
  setItem(key: string, value: string): void {
    this.map.set(key, value);
  }
  removeItem(key: string): void {
    this.map.delete(key);
  }
  clear(): void {
    this.map.clear();
  }
}

const originalWindow = globalThis.window;
const originalFetch = globalThis.fetch;

describe('cloud sponsors service', () => {
  let storage: MemoryStorage;

  beforeEach(() => {
    storage = new MemoryStorage();
    (globalThis as { window?: unknown }).window = { localStorage: storage };
  });

  afterEach(() => {
    (globalThis as { window?: unknown }).window = originalWindow;
    globalThis.fetch = originalFetch;
  });

  it('normalizes valid http(s) endpoints and rejects unsafe schemes', () => {
    expect(resolveSponsorApiEndpoint()).toBe('https://ecpa-sponsor.2026886.xyz/api/v1/sponsors');

    storage.setItem('ecpa.sponsorApiUrl', 'https://sponsors.example.com/');
    expect(resolveSponsorApiEndpoint()).toBe('https://sponsors.example.com/api/v1/sponsors');

    storage.setItem('ecpa.sponsorApiUrl', 'https://sponsors.example.com/api/v1/sponsors');
    expect(resolveSponsorApiEndpoint()).toBe('https://sponsors.example.com/api/v1/sponsors');

    storage.setItem('ecpa.sponsorApiUrl', 'javascript:alert(1)');
    expect(resolveSponsorApiEndpoint()).toBeNull();
  });

  it('fetches, filters unsafe links, resolves relative logos, and caches responses', async () => {
    const endpoint = 'https://sponsors.example.com/api/v1/sponsors';
    globalThis.fetch = (async () =>
      new Response(
        JSON.stringify({
          enabled: true,
          updatedAt: '2026-12-10T00:00:00Z',
          items: [
            {
              id: 'valid-one',
              name: 'ValidOne',
              subtitle: { zh: '中文提示', en: '' },
              url: 'https://valid.example.com/?ref=1',
              logoUrl: '/logos/valid.svg',
            },
            {
              id: 'unsafe-url',
              name: 'Evil',
              subtitle: { zh: '', en: '' },
              url: 'javascript:alert(1)',
              logoUrl: '/logos/evil.svg',
            },
          ],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      )) as unknown as typeof fetch;

    const result = await fetchCloudSponsors(endpoint);
    expect(result).toEqual({
      enabled: true,
      updatedAt: '2026-12-10T00:00:00Z',
      items: [
        {
          id: 'valid-one',
          name: 'ValidOne',
          subtitle: { zh: '中文提示', en: '中文提示' },
          url: 'https://valid.example.com/?ref=1',
          logoUrl: 'https://sponsors.example.com/logos/valid.svg',
        },
      ],
    });

    expect(readCachedSponsors(endpoint)).toEqual(result);
    expect(readCachedSponsors('https://other.example.com/api/v1/sponsors')).toBeNull();
  });

  it('returns empty items when disabled and null on network error', async () => {
    const endpoint = 'https://sponsors.example.com/api/v1/sponsors';
    globalThis.fetch = (async () =>
      new Response(JSON.stringify({ enabled: false, updatedAt: '2026-12-10T00:00:00Z', items: [] }), {
        status: 200,
      })) as unknown as typeof fetch;

    expect(await fetchCloudSponsors(endpoint)).toEqual({
      enabled: false,
      updatedAt: '2026-12-10T00:00:00Z',
      items: [],
    });

    globalThis.fetch = (async () => {
      throw new Error('network down');
    }) as unknown as typeof fetch;
    expect(await fetchCloudSponsors(endpoint)).toBeNull();
  });
});
