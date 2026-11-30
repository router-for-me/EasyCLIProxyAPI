import { emit } from '@tauri-apps/api/event';
import { mockConvertFileSrc, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import {
  createBrowserMockRuntime,
  resolveBrowserMockOptions,
  type BrowserMockScenario,
} from './browserMockRuntime';
import { clampPluginPages, type PluginWebviewMockState } from './pluginMock';
import {
  registerMockWebAuth,
  registerMockWebServerNetwork,
  type WebUiNetworkSettings,
} from '../services/platform';
import './browserMock.css';

const STORAGE_KEY = 'easy-cli-proxy-api.browser-mock-scenario';
const COLLAPSED_KEY = 'easy-cli-proxy-api.browser-mock-collapsed';

export type InstalledBrowserMock = {
  scenario: BrowserMockScenario;
  delayMs: number;
};

function readStoredScenario() {
  try {
    return window.localStorage.getItem(STORAGE_KEY);
  } catch {
    return null;
  }
}

function storeScenario(scenario: BrowserMockScenario) {
  try {
    window.localStorage.setItem(STORAGE_KEY, scenario);
  } catch {
  }
}

function installToolbar(
  scenario: BrowserMockScenario,
  delayMs: number,
  initialHost: string,
) {
  document.getElementById('browser-mock-toolbar')?.remove();

  const toolbar = document.createElement('aside');
  toolbar.id = 'browser-mock-toolbar';
  toolbar.setAttribute('aria-label', 'Browser Mock controls');
  toolbar.title = 'Shown only in regular browser development mode; Mock is disabled in Tauri and production builds.';

  const badge = document.createElement('button');
  badge.type = 'button';
  badge.className = 'browser-mock-badge';
  badge.textContent = 'MOCK';
  badge.setAttribute('aria-label', 'Toggle Browser Mock toolbar');

  const setCollapsed = (collapsed: boolean) => {
    toolbar.dataset.collapsed = collapsed ? 'true' : 'false';
    badge.setAttribute('aria-expanded', collapsed ? 'false' : 'true');
    try {
      window.sessionStorage.setItem(COLLAPSED_KEY, collapsed ? '1' : '0');
    } catch {
    }
  };
  let initialCollapsed = window.innerWidth <= 768;
  try {
    const stored = window.sessionStorage.getItem(COLLAPSED_KEY);
    if (stored === '1') initialCollapsed = true;
    else if (stored === '0') initialCollapsed = false;
  } catch {
  }
  setCollapsed(initialCollapsed);
  badge.addEventListener('click', () => {
    setCollapsed(toolbar.dataset.collapsed !== 'true');
  });

  const select = document.createElement('select');
  select.setAttribute('aria-label', 'Browser Mock scenario');
  const scenarios: Array<[BrowserMockScenario, string]> = [
    ['running', 'Core running'],
    ['stopped', 'Core stopped'],
    ['empty', 'Core not installed'],
    ['error', 'Request error'],
  ];
  scenarios.forEach(([value, label]) => {
    const option = document.createElement('option');
    option.value = value;
    option.textContent = label;
    option.selected = value === scenario;
    select.append(option);
  });
  select.addEventListener('change', () => {
    const next = select.value as BrowserMockScenario;
    storeScenario(next);
    const url = new URL(window.location.href);
    url.searchParams.set('mock', next);
    window.location.assign(url);
  });

  const hostSelect = document.createElement('select');
  hostSelect.setAttribute('aria-label', 'Browser Mock listen host');
  const hosts: Array<[string, string]> = [
    ['127.0.0.1', 'Host 127.0.0.1'],
    ['0.0.0.0', 'Host 0.0.0.0'],
    ['::', 'Host ::'],
    ['192.168.100.100', 'Host 192.168.100.100'],
  ];
  const matchedHost = hosts.some(([value]) => value === initialHost);
  if (!matchedHost) {
    hosts.push([initialHost, `Host ${initialHost || '(empty)'}`]);
  }
  hosts.forEach(([value, label]) => {
    const option = document.createElement('option');
    option.value = value;
    option.textContent = label;
    option.selected = value === initialHost;
    hostSelect.append(option);
  });
  hostSelect.addEventListener('change', () => {
    const url = new URL(window.location.href);
    url.searchParams.set('mockHost', hostSelect.value);
    window.location.assign(url);
  });

  const hint = document.createElement('span');
  hint.textContent = delayMs > 0 ? `${delayMs} ms` : 'Browser debugging';

  toolbar.append(badge, select, hostSelect, hint);
  document.body.append(toolbar);
  document.body.dataset.browserMock = scenario;
}

function installPluginWebviewPlaceholder() {
  document.querySelector('[data-mock-plugin-webview]')?.remove();

  const placeholder = document.createElement('div');
  placeholder.dataset.mockPluginWebview = '';
  placeholder.hidden = true;
  const title = document.createElement('strong');
  title.textContent = 'Native plugin webview';
  const note = document.createElement('p');
  note.textContent = 'The native plugin webview is not available in browser preview. In the desktop app it covers this area.';
  const controls = document.createElement('p');
  controls.textContent = 'Back, reload and open-in-browser controls are injected into the page by the desktop app and can be dragged.';
  const url = document.createElement('code');
  placeholder.append(title, note, controls, url);
  document.body.append(placeholder);

  return (state: PluginWebviewMockState) => {
    placeholder.hidden = !state.visible;
    placeholder.style.left = `${state.bounds.x}px`;
    placeholder.style.top = `${state.bounds.y}px`;
    placeholder.style.width = `${state.bounds.width}px`;
    placeholder.style.height = `${state.bounds.height}px`;
    placeholder.dataset.mockUrl = state.url;
    placeholder.dataset.mockReloads = String(state.reloads);
    placeholder.dataset.mockLabels = JSON.stringify(state.labels);
    url.textContent = state.url;
  };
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

  const searchParams = new URLSearchParams(window.location.search);
  const mockHostParam = searchParams.get('mockHost');
  const mockLanIpParam = searchParams.get('mockLanIp');
  const mockWebUiParam = searchParams.get('mockWebUi');
  const mockWebUiSetup = mockWebUiParam === 'setup';
  const mockWebUiEnabled = mockWebUiParam === '1' || mockWebUiParam === 'true' || mockWebUiSetup;
  const initialHost = mockHostParam !== null ? mockHostParam.trim() : '127.0.0.1';
  const networkOptions = {
    ...(mockHostParam !== null ? { host: initialHost } : {}),
    ...(mockLanIpParam !== null
      ? { lanIp: mockLanIpParam === 'none' || mockLanIpParam.trim() === '' ? null : mockLanIpParam.trim() }
      : {}),
  };

  if (mockWebUiEnabled) {
    let mockWebPassword = mockWebUiSetup ? '' : 'demo1234';
    registerMockWebAuth({
      initialStatus: {
        mode: 'webui',
        authRequired: true,
        authenticated: !mockWebUiSetup,
        authMode: mockWebUiSetup ? 'password' : 'management-key',
        needsSetup: mockWebUiSetup,
        version: '0.3.122',
      },
      setupPassword: async (password) => {
        if (password.length < 8) {
          throw new Error('Password must be at least 8 characters long');
        }
        mockWebPassword = password;
      },
      login: async (password) => {
        if (!mockWebPassword || password !== mockWebPassword) {
          throw new Error('Invalid password');
        }
      },
      logout: async () => undefined,
      changePassword: async (currentPassword, newPassword) => {
        if (!currentPassword.trim()) {
          throw new Error('Current password is incorrect');
        }
        if (newPassword.length < 8) {
          throw new Error('New password must be at least 8 characters long');
        }
        mockWebPassword = newPassword;
      },
    });
    let webUiState: WebUiNetworkSettings = {
      activeHost: '127.0.0.1',
      activePort: 9317,
      savedHost: '127.0.0.1',
      savedPort: 9317,
      hostSource: 'file',
      portSource: 'file',
      allowLan: false,
      noAuth: false,
      tlsEnabled: false,
      restartRequired: false,
      configPath: 'C:\\EasyCLIProxyAPI\\config.toml',
    };
    registerMockWebServerNetwork({
      get: async () => ({ ...webUiState }),
      save: async (host, port) => {
        const normalized = host.trim().replace(/^\[|\]$/g, '');
        if (!normalized) throw new Error('Invalid listen host');
        if (!Number.isInteger(port) || port < 1 || port > 65535) {
          throw new Error('Listen port must be between 1 and 65535');
        }
        webUiState = {
          ...webUiState,
          savedHost: normalized,
          savedPort: port,
          allowLan: !['127.0.0.1', 'localhost', '::1'].includes(normalized.toLowerCase()),
          restartRequired: normalized !== webUiState.activeHost || port !== webUiState.activePort,
        };
        return { ...webUiState };
      },
    });
  } else {
    registerMockWebAuth(null);
    registerMockWebServerNetwork(null);
  }

  const runtime = createBrowserMockRuntime(
    options.mode,
    (event, payload) => {
      queueMicrotask(() => {
        void emit(event, payload);
      });
    },
    options.delayMs,
    clampPluginPages(searchParams.get('mockPluginPages')),
    installPluginWebviewPlaceholder(),
    networkOptions,
  );

  mockIPC((command, payload) => runtime.invoke(command, payload), {
    shouldMockEvents: true,
  });
  installToolbar(options.mode, options.delayMs, initialHost);

  console.info(
    `[Browser Mock] Enabled scenario “${options.mode}”${options.delayMs ? ` with a ${options.delayMs} ms delay` : ''}.`,
    'Use ?mock=running|stopped|empty|error to switch scenarios, or ?mock=off to disable.',
  );
  return { scenario: options.mode, delayMs: options.delayMs };
}
