export type CloudSponsorSubtitle = {
  zh: string;
  en: string;
};

export type CloudSponsorItem = {
  id: string;
  name: string;
  subtitle: CloudSponsorSubtitle;
  url: string;
  logoUrl: string;
};

export type CloudSponsorsPayload = {
  enabled: boolean;
  updatedAt: string;
  items: CloudSponsorItem[];
};

const DEFAULT_SPONSOR_API_URL = 'https://ecpa-sponsor.2026886.xyz';
const OVERRIDE_KEY = 'ecpa.sponsorApiUrl';
const CACHE_KEY = 'ecpa.sponsors.cache.v1';
const CACHE_MAX_AGE_MS = 10 * 60 * 1000;
const FETCH_TIMEOUT_MS = 4_000;

type CachedEntry = {
  endpoint: string;
  fetchedAt: number;
  payload: CloudSponsorsPayload;
};

const isSafeHttpUrl = (raw: string): boolean => {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === 'http:' || parsed.protocol === 'https:';
  } catch {
    return false;
  }
};

export function resolveSponsorApiEndpoint(): string | null {
  let raw = '';
  if (typeof window !== 'undefined') {
    try {
      raw = window.localStorage.getItem(OVERRIDE_KEY)?.trim() ?? '';
    } catch {
      raw = '';
    }
  }
  if (!raw) {
    const env = (import.meta as unknown as { env?: Record<string, string | undefined> }).env;
    raw = env?.VITE_SPONSOR_API_URL?.trim() || DEFAULT_SPONSOR_API_URL;
  }
  if (!raw || !isSafeHttpUrl(raw)) return null;
  const trimmed = raw.replace(/\/+$/, '');
  return /\/api\/v1\/sponsors$/i.test(trimmed) ? trimmed : `${trimmed}/api/v1/sponsors`;
}

function normalizePayload(raw: unknown, endpoint: string): CloudSponsorsPayload | null {
  if (!raw || typeof raw !== 'object') return null;
  const obj = raw as Record<string, unknown>;
  const enabled = obj.enabled === true;
  const updatedAt = typeof obj.updatedAt === 'string' ? obj.updatedAt : '';
  const list = Array.isArray(obj.items) ? obj.items : [];
  if (!enabled) {
    return { enabled: false, updatedAt, items: [] };
  }
  const items: CloudSponsorItem[] = [];
  for (const entry of list) {
    if (!entry || typeof entry !== 'object') continue;
    const rec = entry as Record<string, unknown>;
    const id = typeof rec.id === 'string' ? rec.id.trim() : '';
    const name = typeof rec.name === 'string' ? rec.name.trim() : '';
    const url = typeof rec.url === 'string' ? rec.url.trim() : '';
    if (!id || !name || !isSafeHttpUrl(url)) continue;
    const subObj = rec.subtitle && typeof rec.subtitle === 'object'
      ? (rec.subtitle as Record<string, unknown>)
      : {};
    const zh = typeof subObj.zh === 'string' ? subObj.zh.trim() : '';
    const en = typeof subObj.en === 'string' ? subObj.en.trim() : '';
    let logoUrl = '';
    if (typeof rec.logoUrl === 'string' && rec.logoUrl.trim()) {
      try {
        const resolved = new URL(rec.logoUrl.trim(), endpoint).toString();
        if (isSafeHttpUrl(resolved)) logoUrl = resolved;
      } catch {
        logoUrl = '';
      }
    }
    items.push({
      id,
      name,
      subtitle: { zh: zh || en, en: en || zh },
      url,
      logoUrl,
    });
  }
  return { enabled: true, updatedAt, items };
}

export function readCachedSponsors(endpoint: string): CloudSponsorsPayload | null {
  if (typeof window === 'undefined') return null;
  try {
    const raw = window.localStorage.getItem(CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<CachedEntry>;
    if (parsed.endpoint !== endpoint || typeof parsed.fetchedAt !== 'number') return null;
    if (Date.now() - parsed.fetchedAt > CACHE_MAX_AGE_MS) return null;
    return normalizePayload(parsed.payload, endpoint);
  } catch {
    return null;
  }
}

function writeCachedSponsors(endpoint: string, payload: CloudSponsorsPayload): void {
  if (typeof window === 'undefined') return;
  try {
    const entry: CachedEntry = { endpoint, fetchedAt: Date.now(), payload };
    window.localStorage.setItem(CACHE_KEY, JSON.stringify(entry));
  } catch {
    // Ignore storage quota or private mode errors.
  }
}

export async function fetchCloudSponsors(
  endpoint: string,
  signal?: AbortSignal,
): Promise<CloudSponsorsPayload | null> {
  const controller = new AbortController();
  const onAbort = () => controller.abort();
  signal?.addEventListener('abort', onAbort, { once: true });
  const timer = setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS);
  try {
    const response = await fetch(endpoint, {
      method: 'GET',
      headers: { Accept: 'application/json' },
      signal: controller.signal,
    });
    if (!response.ok) return null;
    const raw = (await response.json().catch(() => null)) as unknown;
    const normalized = normalizePayload(raw, endpoint);
    if (normalized) writeCachedSponsors(endpoint, normalized);
    return normalized;
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', onAbort);
  }
}
