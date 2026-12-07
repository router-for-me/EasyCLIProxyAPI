import { emit } from '@tauri-apps/api/event';
import { mockConvertFileSrc, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { createBrowserMockRuntime, resolveBrowserMockOptions, type BrowserMockScenario } from './browserMockRuntime';
import { clampPluginPages, type PluginWebviewMockState } from './pluginMock';
import { registerMockWebAuth, registerMockWebServerNetwork, type WebUiNetworkSettings } from '../services/platform';
import './browserMock.css';

const STORAGE_KEY = 'easy-cli-proxy-api.browser-mock-scenario';
const COLLAPSED_KEY = 'easy-cli-proxy-api.browser-mock-collapsed';

export type InstalledBrowserMock = { scenario: BrowserMockScenario; delayMs: number };

const tryStorage = <T,>(fn: () => T, fallback: T): T => { try { return fn(); } catch { return fallback; } };
const readStoredScenario = () => tryStorage(() => window.localStorage.getItem(STORAGE_KEY), null);
const storeScenario = (scenario: BrowserMockScenario) => tryStorage(() => window.localStorage.setItem(STORAGE_KEY, scenario), undefined);

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attrs: Record<string, string> = {},
  text?: string,
  children: Node[] = [],
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  if (text !== undefined) node.textContent = text;
  if (children.length) node.append(...children);
  return node;
}

function makeSelect(label: string, items: Array<[string, string]>, current: string, onChange: (value: string) => void) {
  const select = el('select', { 'aria-label': label });
  items.forEach(([value, text]) => {
    const option = el('option', {}, text);
    option.value = value;
    option.selected = value === current;
    select.append(option);
  });
  select.addEventListener('change', () => onChange(select.value));
  return select;
}

function installToolbar(scenario: BrowserMockScenario, delayMs: number, initialHost: string) {
  document.getElementById('browser-mock-toolbar')?.remove();
  const toolbar = el('aside', {
    id: 'browser-mock-toolbar',
    'aria-label': 'Browser Mock controls',
    title: 'Shown only in regular browser development mode; Mock is disabled in Tauri and production builds.',
  });
  const badge = el('button', { type: 'button', class: 'browser-mock-badge', 'aria-label': 'Toggle Browser Mock toolbar' }, 'MOCK');
  const setCollapsed = (collapsed: boolean) => {
    toolbar.dataset.collapsed = String(collapsed);
    badge.setAttribute('aria-expanded', String(!collapsed));
    tryStorage(() => window.sessionStorage.setItem(COLLAPSED_KEY, collapsed ? '1' : '0'), undefined);
  };
  const stored = tryStorage(() => window.sessionStorage.getItem(COLLAPSED_KEY), null);
  setCollapsed(stored === '1' ? true : stored === '0' ? false : window.innerWidth <= 768);
  badge.addEventListener('click', () => setCollapsed(toolbar.dataset.collapsed !== 'true'));

  const navigateWithParam = (key: string, value: string) => {
    const url = new URL(window.location.href);
    url.searchParams.set(key, value);
    window.location.assign(url);
  };
  const select = makeSelect('Browser Mock scenario', [
    ['running', 'Core running'], ['stopped', 'Core stopped'], ['empty', 'Core not installed'], ['error', 'Request error'],
  ], scenario, (next) => { storeScenario(next as BrowserMockScenario); navigateWithParam('mock', next); });

  const hosts: Array<[string, string]> = [
    ['127.0.0.1', 'Host 127.0.0.1'], ['0.0.0.0', 'Host 0.0.0.0'], ['::', 'Host ::'], ['192.168.100.100', 'Host 192.168.100.100'],
  ];
  if (!hosts.some(([value]) => value === initialHost)) hosts.push([initialHost, `Host ${initialHost || '(empty)'}`]);
  const hostSelect = makeSelect('Browser Mock listen host', hosts, initialHost, (next) => navigateWithParam('mockHost', next));

  toolbar.append(badge, select, hostSelect, el('span', {}, delayMs > 0 ? `${delayMs} ms` : 'Browser debugging'));
  document.body.append(toolbar);
  document.body.dataset.browserMock = scenario;
}

function installPluginWebviewPlaceholder() {
  document.querySelector('[data-mock-plugin-webview]')?.remove();
  const url = el('code');
  const placeholder = el('div', {}, undefined, [
    el('strong', {}, 'Native plugin webview'),
    el('p', {}, 'The native plugin webview is not available in browser preview. In the desktop app it covers this area.'),
    el('p', {}, 'Back, reload and open-in-browser controls are injected into the page by the desktop app and can be dragged.'),
    url,
  ]);
  placeholder.dataset.mockPluginWebview = '';
  placeholder.hidden = true;
  document.body.append(placeholder);

  return (state: PluginWebviewMockState) => {
    placeholder.hidden = !state.visible;
    Object.assign(placeholder.style, { left: `${state.bounds.x}px`, top: `${state.bounds.y}px`, width: `${state.bounds.width}px`, height: `${state.bounds.height}px` });
    Object.assign(placeholder.dataset, { mockUrl: state.url, mockReloads: String(state.reloads), mockLabels: JSON.stringify(state.labels) });
    url.textContent = state.url;
  };
}

function configureMockWebUi(enabled: boolean) {
  if (!enabled) {
    registerMockWebAuth(null);
    registerMockWebServerNetwork(null);
    return;
  }
  let mockWebPassword = 'demo1234';
  registerMockWebAuth({
    initialStatus: { mode: 'webui', authRequired: true, authenticated: true, authMode: 'password', version: '0.3.122' },
    login: async (password) => { if (!mockWebPassword || password !== mockWebPassword) throw new Error('Invalid password'); },
    logout: async () => undefined,
    changePassword: async (currentPassword, newPassword) => {
      if (!currentPassword.trim()) throw new Error('Current password is incorrect');
      if (newPassword.length < 8) throw new Error('New password must be at least 8 characters long');
      mockWebPassword = newPassword;
    },
  });
  let webUiState: WebUiNetworkSettings = {
    activeHost: '127.0.0.1', activePort: 9317, savedHost: '127.0.0.1', savedPort: 9317,
    hostSource: 'file', portSource: 'file', allowLan: false, tlsEnabled: false,
    restartRequired: false, configPath: 'C:\\EasyCLIProxyAPI\\config.toml',
  };
  registerMockWebServerNetwork({
    get: async () => ({ ...webUiState }),
    save: async (host, port) => {
      const normalized = host.trim().replace(/^\[|\]$/g, '');
      if (!normalized) throw new Error('Invalid listen host');
      if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Listen port must be between 1 and 65535');
      webUiState = {
        ...webUiState, savedHost: normalized, savedPort: port,
        allowLan: !['127.0.0.1', 'localhost', '::1'].includes(normalized.toLowerCase()),
        restartRequired: normalized !== webUiState.activeHost || port !== webUiState.activePort,
      };
      return { ...webUiState };
    },
  });
}

export function installBrowserMock(): InstalledBrowserMock | null {
  const options = resolveBrowserMockOptions(window.location.search, readStoredScenario());
  if (options.mode === 'off') {
    console.info('[Browser Mock] Disabled via ?mock=off.');
    return null;
  }
  storeScenario(options.mode);
  mockWindows('main');
  mockConvertFileSrc('windows');

  const params = new URLSearchParams(window.location.search);
  const mockHostParam = params.get('mockHost');
  const mockLanIpParam = params.get('mockLanIp');
  const initialHost = mockHostParam !== null ? mockHostParam.trim() : '127.0.0.1';
  configureMockWebUi(params.get('mockWebUi') === '1' || params.get('mockWebUi') === 'true');

  const runtime = createBrowserMockRuntime(
    options.mode,
    (event, payload) => { queueMicrotask(() => { void emit(event, payload); }); },
    options.delayMs,
    clampPluginPages(params.get('mockPluginPages')),
    installPluginWebviewPlaceholder(),
    {
      ...(mockHostParam !== null ? { host: initialHost } : {}),
      ...(mockLanIpParam !== null ? { lanIp: mockLanIpParam === 'none' || mockLanIpParam.trim() === '' ? null : mockLanIpParam.trim() } : {}),
    },
  );

  mockIPC((command, payload) => runtime.invoke(command, payload), { shouldMockEvents: true });
  installToolbar(options.mode, options.delayMs, initialHost);
  console.info(
    `[Browser Mock] Enabled scenario “${options.mode}”${options.delayMs ? ` with a ${options.delayMs} ms delay` : ''}.`,
    'Use ?mock=running|stopped|empty|error to switch scenarios, or ?mock=off to disable.',
  );
  return { scenario: options.mode, delayMs: options.delayMs };
}
