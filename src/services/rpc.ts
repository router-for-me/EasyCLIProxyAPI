import { isTauri as nativeIsTauri, invoke as nativeInvoke } from '@tauri-apps/api/core';
import { listen as nativeListen } from '@tauri-apps/api/event';
import { useSyncExternalStore } from 'react';

export type RuntimeMode = 'desktop' | 'webui';
export type RuntimeCapabilities = {
  mode: RuntimeMode;
  canOpenLocalBrowser: boolean;
  canOpenFileManager: boolean;
  canLaunchDesktopApps: boolean;
  canSelfUpdate: boolean;
  supportsNativePluginWebview: boolean;
  supportsNativeDialog: boolean;
  supportsTray: boolean;
  supportsAutostart: boolean;
  supportsWindowMaterial: boolean;
  appVersion: string;
  dataDir: string;
};
export type WebAuthMode = 'password' | 'none';
export type WebAuthStatus = {
  mode: 'desktop' | 'webui' | 'browser';
  authRequired: boolean;
  authenticated: boolean;
  authMode: WebAuthMode;
  version: string;
};
export type WebUiSettingSource = 'cli' | 'env' | 'file' | 'default';
export type WebUiNetworkSettings = {
  activeHost: string;
  activePort: number;
  savedHost: string;
  savedPort: number;
  hostSource: WebUiSettingSource;
  portSource: WebUiSettingSource;
  allowLan: boolean;
  tlsEnabled: boolean;
  restartRequired: boolean;
  configPath: string;
};
export type ServerPathEntry = { name: string; path: string; isDir: boolean; size?: number | null };
export type ServerPathListing = { currentPath: string; parentPath: string | null; entries: ServerPathEntry[] };
export type StagedUploadResult = { path: string; fileName: string; size: number };
export type ServerFileFilter = { name: string; extensions: string[] };
export type ServerPathPickerOptions = {
  title?: string;
  defaultPath?: string;
  directory?: boolean;
  filters?: ServerFileFilter[];
};

const makeCapabilities = (mode: RuntimeMode, flag: boolean, appVersion = ''): RuntimeCapabilities => ({
  mode,
  canOpenLocalBrowser: flag,
  canOpenFileManager: flag,
  canLaunchDesktopApps: flag,
  canSelfUpdate: flag,
  supportsNativePluginWebview: flag,
  supportsNativeDialog: flag,
  supportsTray: flag,
  supportsAutostart: flag,
  supportsWindowMaterial: flag,
  appVersion,
  dataDir: '',
});

const DEFAULT_DESKTOP_CAPABILITIES = makeCapabilities('desktop', true);
const DEFAULT_WEBUI_CAPABILITIES = makeCapabilities('webui', false);

let webUiDetected = false;
let authSnapshot: WebAuthStatus = {
  mode: nativeIsTauri() ? 'desktop' : 'browser',
  authRequired: false,
  authenticated: nativeIsTauri(),
  authMode: 'none',
  version: '',
};
let capabilitiesSnapshot: RuntimeCapabilities = DEFAULT_DESKTOP_CAPABILITIES;

const authListeners = new Set<() => void>();
const capabilityListeners = new Set<() => void>();

function setAuthSnapshot(next: WebAuthStatus) {
  if (
    authSnapshot.mode === next.mode
    && authSnapshot.authRequired === next.authRequired
    && authSnapshot.authenticated === next.authenticated
    && authSnapshot.authMode === next.authMode
    && authSnapshot.version === next.version
  ) return;
  authSnapshot = next;
  authListeners.forEach((listener) => listener());
}

function setCapabilitiesSnapshot(next: RuntimeCapabilities) {
  capabilitiesSnapshot = next;
  capabilityListeners.forEach((listener) => listener());
}

const subscribeTo = (set: Set<() => void>) => (listener: () => void): (() => void) => {
  set.add(listener);
  return () => { set.delete(listener); };
};

export const isDesktopApp = (): boolean => nativeIsTauri();
export const isWebUi = (): boolean => !nativeIsTauri() && webUiDetected;
export const hasBackend = (): boolean => isDesktopApp() || isWebUi();

export const getWebAuthSnapshot = (): WebAuthStatus => authSnapshot;
export const subscribeWebAuth = subscribeTo(authListeners);
export const useWebAuthStatus = (): WebAuthStatus =>
  useSyncExternalStore(subscribeWebAuth, getWebAuthSnapshot, getWebAuthSnapshot);

export const getRuntimeCapabilities = (): RuntimeCapabilities => capabilitiesSnapshot;
export const subscribeRuntimeCapabilities = subscribeTo(capabilityListeners);
export const useRuntimeCapabilities = (): RuntimeCapabilities =>
  useSyncExternalStore(subscribeRuntimeCapabilities, getRuntimeCapabilities, getRuntimeCapabilities);

function markWebUnauthenticated() {
  if (!webUiDetected) return;
  closeSseStream();
  setAuthSnapshot({ ...authSnapshot, authenticated: false });
}

type WebApiEnvelope<T> = { ok?: boolean; data?: T; error?: unknown };

async function webFetch<T>(
  url: string,
  options: {
    method?: 'GET' | 'POST';
    json?: unknown;
    body?: BodyInit;
    errorLabel: string;
    requireData?: boolean;
    handle401?: boolean;
    rawError?: boolean;
  },
): Promise<T> {
  const headers: Record<string, string> = { 'X-ECPA-Client': 'webui' };
  let body: BodyInit | undefined = options.body;
  if (options.json !== undefined) {
    headers['Content-Type'] = 'application/json';
    body = JSON.stringify(options.json);
  }
  const response = await fetch(url, {
    method: options.method ?? 'POST',
    credentials: 'same-origin',
    headers,
    body,
  });
  if (options.handle401 !== false && response.status === 401) {
    markWebUnauthenticated();
    throw new Error('Authentication required');
  }
  const parsed = (await response.json().catch(() => null)) as WebApiEnvelope<T> | null;
  const fallback = `${options.errorLabel} (${response.status})`;
  if (!parsed || typeof parsed !== 'object') throw new Error(fallback);
  if (options.rawError) {
    if (!parsed.ok) throw parsed.error ?? fallback;
    return parsed.data as T;
  }
  if (!response.ok || !parsed.ok || (options.requireData && !parsed.data)) {
    throw new Error((typeof parsed.error === 'string' && parsed.error) || fallback);
  }
  return parsed.data as T;
}

export async function loadRuntimeCapabilities(): Promise<RuntimeCapabilities> {
  if (!hasBackend()) return capabilitiesSnapshot;
  try {
    const caps = await invoke<RuntimeCapabilities>('get_runtime_capabilities');
    if (caps && typeof caps === 'object' && (caps.mode === 'desktop' || caps.mode === 'webui')) {
      setCapabilitiesSnapshot(caps);
      return caps;
    }
  } catch {
    if (isWebUi()) setCapabilitiesSnapshot({ ...DEFAULT_WEBUI_CAPABILITIES, appVersion: authSnapshot.version });
  }
  return capabilitiesSnapshot;
}

export async function initializeRuntimeTransport(): Promise<WebAuthStatus> {
  if (isDesktopApp()) {
    setAuthSnapshot({ mode: 'desktop', authRequired: false, authenticated: true, authMode: 'none', version: '' });
    void loadRuntimeCapabilities();
    return authSnapshot;
  }
  if (typeof window === 'undefined' || typeof fetch !== 'function') return authSnapshot;
  try {
    const response = await fetch('/api/auth/status', {
      method: 'GET',
      credentials: 'same-origin',
      headers: { Accept: 'application/json' },
    });
    if (response.ok && (response.headers.get('content-type') ?? '').includes('application/json')) {
      const data = (await response.json()) as Partial<WebAuthStatus>;
      if (data && data.mode === 'webui') {
        webUiDetected = true;
        const authRequired = Boolean(data.authRequired);
        const authMode: WebAuthMode =
          data.authMode === 'password' || data.authMode === 'none'
            ? data.authMode
            : authRequired ? 'password' : 'none';
        const next: WebAuthStatus = {
          mode: 'webui',
          authRequired,
          authenticated: Boolean(data.authenticated),
          authMode,
          version: typeof data.version === 'string' ? data.version : '',
        };
        setAuthSnapshot(next);
        setCapabilitiesSnapshot({ ...DEFAULT_WEBUI_CAPABILITIES, appVersion: next.version });
        if (next.authenticated) await loadRuntimeCapabilities();
        return next;
      }
    }
  } catch {
    // No WebUI backend reachable (e.g. standalone Vite dev server using browserMock).
  }
  return authSnapshot;
}

export async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isWebUi()) return nativeInvoke<T>(command, args);
  return webFetch<T>(`/api/rpc/${encodeURIComponent(command)}`, {
    json: args ?? {},
    errorLabel: `RPC ${command} failed`,
    rawError: true,
  });
}

// Shared SSE event bus for WebUI mode
type EventHandler<T = unknown> = (event: { payload: T }) => void;
const sseHandlers = new Map<string, Set<EventHandler>>();
let eventSource: EventSource | null = null;
let sseReconnectTimer: ReturnType<typeof setTimeout> | null = null;

function closeSseStream() {
  if (sseReconnectTimer !== null) { clearTimeout(sseReconnectTimer); sseReconnectTimer = null; }
  if (eventSource) { eventSource.close(); eventSource = null; }
}

function ensureSseStream() {
  if (!isWebUi() || !authSnapshot.authenticated || eventSource || typeof EventSource === 'undefined' || sseHandlers.size === 0) return;
  const source = new EventSource('/api/events', { withCredentials: true });
  eventSource = source;
  source.addEventListener('ecpa', (raw: Event) => {
    const data = (raw as MessageEvent<string>).data;
    if (!data) return;
    try {
      const parsed = JSON.parse(data) as { event?: string; payload?: unknown };
      const listeners = parsed.event ? sseHandlers.get(parsed.event) : undefined;
      if (!listeners?.size) return;
      listeners.forEach((fn) => {
        try { fn({ payload: parsed.payload }); } catch (error) { console.error(`WebUI event handler failed for ${parsed.event}`, error); }
      });
    } catch { /* Ignore malformed frames */ }
  });
  source.onerror = () => {
    if (eventSource !== source) return;
    source.close();
    eventSource = null;
    if (!authSnapshot.authenticated || sseHandlers.size === 0 || sseReconnectTimer !== null) return;
    sseReconnectTimer = setTimeout(() => { sseReconnectTimer = null; ensureSseStream(); }, 2000);
  };
}

export async function listen<T>(event: string, handler: (event: { payload: T }) => void): Promise<() => void> {
  if (!isWebUi()) return nativeListen<T>(event, handler);
  let set = sseHandlers.get(event);
  if (!set) { set = new Set(); sseHandlers.set(event, set); }
  const wrapped = handler as EventHandler;
  set.add(wrapped);
  ensureSseStream();
  return () => {
    const existing = sseHandlers.get(event);
    if (!existing) return;
    existing.delete(wrapped);
    if (existing.size === 0) sseHandlers.delete(event);
    if (sseHandlers.size === 0) closeSseStream();
  };
}

type MockWebAuthHandler = {
  initialStatus: WebAuthStatus;
  login: (password: string) => Promise<void>;
  logout: () => Promise<void>;
  changePassword: (currentPassword: string, newPassword: string) => Promise<void>;
};
let mockWebAuthHandler: MockWebAuthHandler | null = null;

export function registerMockWebAuth(handler: MockWebAuthHandler | null): void {
  mockWebAuthHandler = handler;
  if (handler) setAuthSnapshot(handler.initialStatus);
}

export const webAuth = {
  async login(password: string, remember = false): Promise<void> {
    if (mockWebAuthHandler) {
      await mockWebAuthHandler.login(password);
      setAuthSnapshot({ ...authSnapshot, mode: 'webui', authenticated: true });
      return;
    }
    await webFetch('/api/auth/login', { json: { password, remember }, errorLabel: 'Login failed', handle401: false });
    setAuthSnapshot({ ...authSnapshot, mode: 'webui', authenticated: true });
    await loadRuntimeCapabilities();
    ensureSseStream();
  },
  async logout(): Promise<void> {
    if (mockWebAuthHandler) {
      await mockWebAuthHandler.logout();
      setAuthSnapshot({ ...authSnapshot, authenticated: !authSnapshot.authRequired });
      return;
    }
    closeSseStream();
    await fetch('/api/auth/logout', { method: 'POST', credentials: 'same-origin', headers: { 'X-ECPA-Client': 'webui' } }).catch(() => undefined);
    setAuthSnapshot({ ...authSnapshot, authenticated: !authSnapshot.authRequired });
  },
  async changePassword(currentPassword: string, newPassword: string): Promise<void> {
    if (mockWebAuthHandler) { await mockWebAuthHandler.changePassword(currentPassword, newPassword); return; }
    await webFetch('/api/auth/password', { json: { currentPassword, newPassword }, errorLabel: 'Failed to update password' });
  },
};

type MockWebServerNetworkHandler = {
  get: () => Promise<WebUiNetworkSettings>;
  save: (host: string, port: number) => Promise<WebUiNetworkSettings>;
};
let mockWebServerNetworkHandler: MockWebServerNetworkHandler | null = null;
export function registerMockWebServerNetwork(handler: MockWebServerNetworkHandler | null): void {
  mockWebServerNetworkHandler = handler;
}
export const hasWebServerNetworkSettings = (): boolean => isWebUi() || mockWebServerNetworkHandler !== null;

export const webServer = {
  getNetworkSettings: (): Promise<WebUiNetworkSettings> =>
    mockWebServerNetworkHandler
      ? mockWebServerNetworkHandler.get()
      : webFetch<WebUiNetworkSettings>('/api/webui/network', {
          method: 'GET',
          errorLabel: 'Failed to load WebUI network settings',
          requireData: true,
        }),
  saveNetworkSettings: (host: string, port: number): Promise<WebUiNetworkSettings> =>
    mockWebServerNetworkHandler
      ? mockWebServerNetworkHandler.save(host, port)
      : webFetch<WebUiNetworkSettings>('/api/webui/network', {
          json: { host, port },
          errorLabel: 'Failed to save WebUI network settings',
          requireData: true,
        }),
};

export async function uploadTempFile(file: File): Promise<StagedUploadResult> {
  const form = new FormData();
  form.append('file', file, file.name);
  return webFetch<StagedUploadResult>('/api/upload/temp', { body: form, errorLabel: 'Upload failed', requireData: true });
}

export function pickBrowserFile(accept: string): Promise<File | null> {
  return new Promise<File | null>((resolve) => {
    if (typeof document === 'undefined') { resolve(null); return; }
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = accept;
    input.style.display = 'none';
    let settled = false;
    const finish = (file: File | null) => {
      if (settled) return;
      settled = true;
      window.removeEventListener('focus', onWindowFocus);
      input.remove();
      resolve(file);
    };
    const onWindowFocus = () => setTimeout(() => finish(input.files?.[0] ?? null), 300);
    input.addEventListener('change', () => finish(input.files?.[0] ?? null));
    input.addEventListener('cancel', () => finish(null));
    document.body.appendChild(input);
    window.addEventListener('focus', onWindowFocus);
    input.click();
  });
}

export const browseServerPath = (args: {
  path?: string | null;
  directoriesOnly?: boolean;
  extensions?: string[];
}): Promise<ServerPathListing> => invoke<ServerPathListing>('browse_server_path', args);

type ServerPathPickerHandler = (options: ServerPathPickerOptions) => Promise<string | null>;
let serverPathPickerHandler: ServerPathPickerHandler | null = null;
export function registerServerPathPicker(handler: ServerPathPickerHandler | null) { serverPathPickerHandler = handler; }
export const requestServerPathPicker = async (options: ServerPathPickerOptions): Promise<string | null> =>
  serverPathPickerHandler ? serverPathPickerHandler(options) : null;
