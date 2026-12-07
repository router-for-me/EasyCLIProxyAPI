import { onConnectionTargetChange, remoteTargetRevision } from './remoteCpa';
import { invoke } from './platform';
import { getCurrentLocale, translate } from '../i18n';
import { formatCachedDate } from './intlCache';

export type ManagementJson = Record<string, unknown> | unknown[] | string | number | boolean | null;
type ManagementRequestOptions = {
  query?: Record<string, string | number | boolean | undefined>;
  body?: ManagementJson;
  timeoutMs?: number;
};

let credentialsInFlight: { targetRevision: number | undefined; promise: Promise<unknown> } | null = null;

export function invalidateCredentialsCache(): void {
  credentialsInFlight = null;
}

onConnectionTargetChange(() => invalidateCredentialsCache());

const normalizeQuery = (query?: ManagementRequestOptions['query']): Record<string, string> | undefined => {
  if (!query) return undefined;
  const normalized: Record<string, string> = {};
  for (const [key, value] of Object.entries(query)) {
    if (value !== undefined) normalized[key] = String(value);
  }
  return Object.keys(normalized).length > 0 ? normalized : undefined;
};

async function request<T = ManagementJson>(method: string, path: string, options: ManagementRequestOptions = {}): Promise<T> {
  const targetRevision = remoteTargetRevision();
  const query = normalizeQuery(options.query);
  if (method !== 'GET' && (path.startsWith('/credentials') || path.startsWith('/oauth'))) {
    credentialsInFlight = null;
  }
  if (method === 'GET' && path === '/credentials' && !query) {
    if (credentialsInFlight && credentialsInFlight.targetRevision === targetRevision) {
      return credentialsInFlight.promise as Promise<T>;
    }
    const pending = invoke<T>('management_request', {
      request: { targetRevision, method, path, query, body: options.body, timeoutMs: options.timeoutMs },
    });
    const entry = { targetRevision, promise: pending };
    credentialsInFlight = entry;
    void pending.finally(() => {
      if (credentialsInFlight === entry) credentialsInFlight = null;
    });
    return pending;
  }
  return invoke<T>('management_request', {
    request: { targetRevision, method, path, query, body: options.body, timeoutMs: options.timeoutMs },
  });
}

async function optionalConfigValue(path: string, fallback: ManagementJson, options: ManagementRequestOptions = {}): Promise<unknown> {
  try {
    return await invoke<unknown>('management_request', {
      request: { targetRevision: remoteTargetRevision(), method: 'GET', path, query: normalizeQuery(options.query), timeoutMs: options.timeoutMs },
    });
  } catch (error) {
    const message = error instanceof Error ? error.message : error;
    if (message === 'Management API error (404): not_found') return fallback;
    throw error;
  }
}

// Native v8 groups: callers keep keys and overrides intact through every edit.
export const providerGroupsApi = {
  get: async (section: string): Promise<Record<string, unknown>[]> => {
    const value = await optionalConfigValue(`/config/api-keys/${section.replace(/-api-key$/, '')}`, [], {});
    if (!Array.isArray(value) || !value.every(isRecord)) throw new Error('Invalid provider group response');
    return value;
  },
  put: (section: string, groups: Record<string, unknown>[]) =>
    request('PUT', `/config/api-keys/${section.replace(/-api-key$/, '')}`, { body: groups }),
};

export const managementApi = {
  get: <T = ManagementJson>(path: string, query?: ManagementRequestOptions['query']) => request<T>('GET', path, { query }),
  post: <T = ManagementJson>(path: string, body?: ManagementJson, options: Pick<ManagementRequestOptions, 'timeoutMs'> = {}) =>
    request<T>('POST', path, { ...options, body }),
  put: <T = ManagementJson>(path: string, body?: ManagementJson) => request<T>('PUT', path, { body }),
  patch: <T = ManagementJson>(path: string, body?: ManagementJson) => request<T>('PATCH', path, { body }),
  delete: <T = ManagementJson>(path: string, options: ManagementRequestOptions = {}) => request<T>('DELETE', path, options),
  uploadAuthFile: async (file: File) => {
    credentialsInFlight = null;
    const targetRevision = remoteTargetRevision();
    const data = Array.from(new Uint8Array(await file.arrayBuffer()));
    return invoke<ManagementJson>('upload_auth_file', { targetRevision, name: file.name, data });
  },
  openAuthFilesDirectory: () => invoke<void>('open_auth_files_directory'),
};

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function readString(value: unknown, ...keys: string[]): string {
  if (!isRecord(value)) return '';
  for (const key of keys) {
    const candidate = value[key];
    if (candidate === undefined || candidate === null) continue;
    const text = String(candidate).trim();
    if (text) return text;
  }
  return '';
}

export function readBoolean(value: unknown, ...keys: string[]): boolean {
  if (!isRecord(value)) return false;
  for (const key of keys) {
    if (typeof value[key] === 'boolean') return value[key] as boolean;
  }
  return false;
}

export function readNumber(value: unknown, ...keys: string[]): number | null {
  if (!isRecord(value)) return null;
  for (const key of keys) {
    const candidate = value[key];
    const parsed = typeof candidate === 'number' ? candidate : Number(candidate);
    if (Number.isFinite(parsed)) return parsed;
  }
  return null;
}

export function responseList(payload: unknown, key: string): Record<string, unknown>[] {
  return isRecord(payload) && Array.isArray(payload[key]) ? payload[key].filter(isRecord) : [];
}

export function maskSecret(value: string): string {
  const normalized = value.trim();
  if (!normalized) return translate(getCurrentLocale(), 'management.notConfigured');
  return normalized.length <= 8 ? `${normalized.slice(0, 2)}••••` : `${normalized.slice(0, 4)}••••${normalized.slice(-4)}`;
}

const FORMAT_DATE_OPTIONS: Intl.DateTimeFormatOptions = {
  month: '2-digit',
  day: '2-digit',
  hour: '2-digit',
  minute: '2-digit',
};

export function formatDate(value: unknown): string {
  if (value === undefined || value === null || value === '') return '—';
  const numeric = typeof value === 'number' ? value : Number(value);
  const date = Number.isFinite(numeric) ? new Date(numeric < 1e12 ? numeric * 1000 : numeric) : new Date(String(value));
  return Number.isNaN(date.getTime()) ? String(value) : formatCachedDate(getCurrentLocale(), date, FORMAT_DATE_OPTIONS);
}

export const normalizeAuthIndex = (value: unknown): string =>
  typeof value === 'string' || typeof value === 'number' ? String(value).trim() : '';

type ApiErrorDetail = { message: string; code: string };
const emptyDetail = (): ApiErrorDetail => ({ message: '', code: '' });
const mergeDetail = (a: ApiErrorDetail, b: ApiErrorDetail): ApiErrorDetail => ({ message: a.message || b.message, code: a.code || b.code });

const errorCodeFromRecord = (value: Record<string, unknown>): string => {
  for (const key of ['code', 'error_code', 'errorCode']) {
    const c = value[key];
    if (typeof c === 'number' && Number.isFinite(c)) return String(Math.trunc(c));
    if (typeof c === 'string') { const t = c.trim(); if (t && t.length <= 64) return t; }
  }
  return '';
};

const detailFromPayload = (value: unknown, depth = 0): ApiErrorDetail => {
  if (value === null || value === undefined || depth > 3) return emptyDetail();
  if (typeof value === 'string') {
    const text = value.trim();
    if (!text) return emptyDetail();
    try {
      const nested = detailFromPayload(JSON.parse(text), depth + 1);
      if (nested.message || nested.code) return nested;
    } catch {}
    return { message: text, code: '' };
  }
  if (typeof value === 'number' || typeof value === 'boolean') return { message: String(value), code: '' };
  if (Array.isArray(value)) {
    let detail = emptyDetail();
    for (const item of value) {
      detail = mergeDetail(detail, detailFromPayload(item, depth + 1));
      if (detail.message && detail.code) break;
    }
    return detail;
  }
  if (isRecord(value)) {
    let detail: ApiErrorDetail = { message: '', code: errorCodeFromRecord(value) };
    for (const key of ['message', 'error', 'detail', 'error_description', 'title']) {
      detail = mergeDetail(detail, detailFromPayload(value[key], depth + 1));
      if (detail.message && detail.code) break;
    }
    return detail;
  }
  return emptyDetail();
};

const mentionsHttpStatus = (text: string, status: number): boolean =>
  Boolean(status) && (text.trim() === String(status) || new RegExp(`(?:\\bhttp\\s*|\\(|\\[|^|\\s)${status}(?:\\b|\\)|\\]|\\s|$)`, 'i').test(text));

export function apiCallErrorMessage(
  response: Record<string, unknown>,
  fallback = translate(getCurrentLocale(), 'management.error.upstream'),
): string {
  const locale = getCurrentLocale();
  const rawStatus = Number(response.status_code ?? response.statusCode ?? response.status ?? 0);
  const status = Number.isFinite(rawStatus) && rawStatus > 0 ? Math.trunc(rawStatus) : 0;
  const detail = detailFromPayload(response.body ?? response.bodyText);
  const message = status > 0 && detail.message.trim() === String(status) ? '' : detail.message;
  const code = detail.code.trim();
  const showCode = Boolean(code && code !== String(status) && code.toLowerCase() !== message.toLowerCase() && !message.toLowerCase().includes(code.toLowerCase()));
  const text = message ? (showCode ? `${message} (${code})` : message) : code;
  if (status > 0 && (status < 200 || status >= 300) && text && !mentionsHttpStatus(text, status)) {
    return translate(locale, 'management.error.upstreamHttpDetail', { status, message: text });
  }
  if (text) return text;
  return status > 0 ? translate(locale, 'management.error.upstreamHttp', { status }) : fallback;
}
