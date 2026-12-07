export type StorageKind = 'local' | 'session';

function resolveStorage(kind: StorageKind): Storage | null {
  try {
    if (typeof window !== 'undefined') {
      return kind === 'session' ? window.sessionStorage : window.localStorage;
    }
    if (typeof globalThis !== 'undefined') {
      return kind === 'session'
        ? (globalThis as { sessionStorage?: Storage }).sessionStorage ?? null
        : (globalThis as { localStorage?: Storage }).localStorage ?? null;
    }
  } catch {
    // Storage access can throw in restricted or sandboxed environments.
  }
  return null;
}

export function readStorage(key: string, kind: StorageKind = 'local'): string | null {
  try {
    return resolveStorage(kind)?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

export function writeStorage(key: string, value: string, kind: StorageKind = 'local'): boolean {
  try {
    const storage = resolveStorage(kind);
    if (!storage) return false;
    storage.setItem(key, value);
    return true;
  } catch {
    return false;
  }
}

export function removeStorage(key: string, kind: StorageKind = 'local'): boolean {
  try {
    const storage = resolveStorage(kind);
    if (!storage) return false;
    storage.removeItem(key);
    return true;
  } catch {
    return false;
  }
}

export function readJsonStorage<T>(key: string, fallback: T, kind: StorageKind = 'local'): T {
  const raw = readStorage(key, kind);
  if (!raw) return fallback;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

export function writeJsonStorage(key: string, value: unknown, kind: StorageKind = 'local'): boolean {
  try {
    return writeStorage(key, JSON.stringify(value), kind);
  } catch {
    return false;
  }
}

export function readBoolStorage(key: string, fallback = false, kind: StorageKind = 'local'): boolean {
  const raw = readStorage(key, kind);
  if (raw === null) return fallback;
  return raw === 'true';
}

export function writeBoolStorage(key: string, value: boolean, kind: StorageKind = 'local'): boolean {
  return writeStorage(key, String(value), kind);
}
