import { isThemeSelection, type ThemeSelection } from '../themes/types';
import type { AppUpdateInfo } from '../services/appUpdates';
import { defaultAutoUpdateSettings, validateAutoUpdateSettings, type AutoUpdateStatus, type AutoUpdateSettings } from '../services/autoUpdate';
import { applyTemplateChanges, readTemplatePath, sameTemplateValue, type TemplateConfigChange } from '../services/templateConfig';
import { requestBucketRangeLabel } from '../services/authFileRequests';
import { createPluginMock, type PluginWebviewMockState } from './pluginMock';
import { createAccountSwitchMock } from './accountSwitchMock';
import { createRankingMock } from './rankingMock';
import { createQuotaMock, createQuotaMockFiles } from './quotaMock';
import { normalizeAuthFileTags } from '../services/authFiles';
import { hasDeepSeekArgumentConflict, parseAgentLaunchArguments } from '../services/agentLaunchArguments';
import { DEFAULT_ACP_POOL_SETTINGS, type AcpAccountRuntime, type AcpPoolSettings, type AcpStatus } from '../services/acp';
import type { ModelPrice, UsageQuery } from '../services/usage';
import { filterMockUsage, mockUsageAnalysis, mockUsageOverview, mockUsagePricing } from './usageMock';
import { initialMockConfigYaml } from './configDocumentFixture';
import type { ConfigDocument, KeyRemark } from '../services/configDocument';

export type BrowserMockScenario = 'running' | 'stopped' | 'empty' | 'error';
export type BrowserMockMode = BrowserMockScenario | 'off';
export type BrowserMockOptions = { mode: BrowserMockMode; delayMs: number };
export type BrowserMockRuntime = { scenario: BrowserMockScenario; invoke: (command: string, payload?: unknown) => Promise<unknown> };
export type BrowserMockNetworkOptions = { host?: string; lanIp?: string | null };

type JsonObject = Record<string, unknown>;
type EmitMockEvent = (event: string, payload: unknown) => void;

const SCENARIOS = new Set<BrowserMockScenario>(['running', 'stopped', 'empty', 'error']);
const BUNDLED_CORE = { version: '7.3.15', assetName: 'CLIProxyAPI_7.3.15_windows_amd64.zip' };
const MOCK_CUSTOM_THEME = {
  schemaVersion: 1, id: 'harbor-dark', appearance: 'dark', windowBackground: '#0E1A1F',
  name: { en: 'Harbor', 'zh-CN': '港湾', ja: 'ハーバー' },
  description: { en: 'Deep teal surfaces with a sea-glass accent', 'zh-CN': '深青底色与海玻璃色点缀', ja: '深い青緑とシーグラスのアクセント' },
  tokens: {
    workspaceBackground: '#0E1A1F', surface: '#14242B', softSurface: '#1A2E36', hoverBackground: '#213842',
    textPrimary: '#E6F1F2', textSecondary: '#B7CACD', textTertiary: '#8FA7AB', textMuted: '#7D959A',
    border: '#2A434C', borderSubtle: '#1F353D', accent: '#6FD3C1', accentStrong: '#8FE0D1',
    accentSoft: '#1D3B3A', accentContrast: '#0E1A1F', sidebarBackground: '#0B151A', popoverBackground: '#14242B',
  },
};
const PROVIDER_SECTIONS = [
  'gemini-api-key', 'interactions-api-key', 'vertex-api-key', 'codex-api-key',
  'claude-api-key', 'xai-api-key', 'meta-api-key', 'openai-compatibility',
] as const;
type ProviderSection = (typeof PROVIDER_SECTIONS)[number];
const v8ProviderName = (section: ProviderSection) => section.replace(/-api-key$/, '');
const SHARED_PROVIDER_FIELDS = new Set([
  'priority', 'prefix', 'proxy-url', 'headers', 'models', 'excluded-models',
  'disable-cooling', 'request-retry', 'request-scoped-errors',
]);

const clone = <Value,>(value: Value): Value => structuredClone(value);
const sleep = (delayMs: number) => delayMs > 0 ? new Promise<void>((r) => globalThis.setTimeout(r, delayMs)) : Promise.resolve();
const asObject = (value: unknown): JsonObject => typeof value === 'object' && value !== null && !Array.isArray(value) ? value as JsonObject : {};
const asArray = (value: unknown): unknown[] => Array.isArray(value) ? value : [];
const readString = (value: unknown) => typeof value === 'string' ? value : '';
const readNumber = (value: unknown, fallback = 0) => { const n = typeof value === 'number' ? value : Number(value); return Number.isFinite(n) ? n : fallback; };
const isoHoursAgo = (hours: number) => new Date(Date.now() - hours * 3_600_000).toISOString();

function groupProviderRecords(section: ProviderSection, records: JsonObject[]): JsonObject[] {
  return records.map((record, index) => {
    if (section === 'openai-compatibility') {
      const group: JsonObject = { ...clone(record), keys: asArray(record['api-key-entries']).map((item) => clone(asObject(item))) };
      delete group['api-key-entries'];
      return group;
    }
    const group: JsonObject = { name: readString(record.name).trim() || `${v8ProviderName(section)}-${index + 1}` };
    const key: JsonObject = {};
    for (const [field, value] of Object.entries(record)) {
      if (field === 'base-url' || SHARED_PROVIDER_FIELDS.has(field)) group[field] = clone(value);
      else key[field] = clone(value);
    }
    group.keys = [key];
    return group;
  });
}

export function resolveBrowserMockOptions(search: string, storedScenario?: string | null): BrowserMockOptions {
  const params = new URLSearchParams(search);
  const requested = params.get('mock');
  const mode: BrowserMockMode = requested === 'off' ? 'off'
    : SCENARIOS.has(requested as BrowserMockScenario) ? requested as BrowserMockScenario
      : SCENARIOS.has(storedScenario as BrowserMockScenario) ? storedScenario as BrowserMockScenario : 'running';
  const delay = Number(params.get('mockDelay') ?? 0);
  return { mode, delayMs: Number.isFinite(delay) ? Math.max(0, Math.min(5_000, Math.round(delay))) : 0 };
}

type BrowserMockState = ReturnType<typeof createState>;

function createCoreStatus(scenario: BrowserMockScenario) {
  const installed = scenario !== 'empty';
  const running = scenario === 'running';
  return {
    installed, running, ready: running, starting: false, managed: running,
    processId: running ? 42817 : null, currentVersion: installed ? '7.3.15' : null,
    installDir: 'C:\\EasyCLIProxyAPI\\cpa-core',
    binaryPath: installed ? 'C:\\EasyCLIProxyAPI\\cpa-core\\cli-proxy-api.exe' : null,
    message: running ? 'Browser Mock core is running' : installed ? 'Browser Mock core is stopped' : 'Browser Mock core is not installed',
  };
}

function createUsageEvents() {
  const models = ['gpt-5.2-codex', 'claude-sonnet-4-6', 'gemini-3-pro'];
  const longError = 'Mock upstream rate limit exceeded: this preview account reached its per-minute request allowance while several parallel jobs were active. The proxy retried the request three times, but every attempt received HTTP 429. Retry after 45 seconds or reduce the number of concurrent requests. If this keeps happening, check the provider quota and the client retry policy. Diagnostic context: route=/v1/responses, attempt=3/3, window=60s, trace=preview_long_error_0123456789abcdefghijklmnopqrstuvwxyz_0123456789abcdefghijklmnopqrstuvwxyz.';
  const makeEvent = (
    id: string, row_id: string, timestamp: string, latency_ms: number, ttft_ms: number | null,
    source: string, source_display: string, provider: string, auth_index: string, auth_type: string,
    client_agent: string, request_id: string, model: string, endpoint: string,
    input: number, output: number, reasoning: number, cacheRead: number,
    extra: { failed?: boolean; canceled?: boolean; failure_status?: number; failure_body?: string; reasoning_effort?: string; service_tier?: string; response_service_tier?: string } = {},
  ) => ({
    id, row_id, timestamp, latency_ms, ttft_ms, source, source_display,
    failed: extra.failed ?? false, canceled: extra.canceled ?? false,
    failure_status: extra.failure_status ?? 0, failure_body: extra.failure_body ?? '',
    provider, auth_index, auth_type, client_agent, request_id, response_model: model, model, alias: '',
    reasoning_effort: extra.reasoning_effort ?? 'medium',
    service_tier: extra.service_tier ?? 'default', response_service_tier: extra.response_service_tier ?? 'default',
    endpoint, api_key_hash: 'mock-key-hash', api_key_display: 'sk-mock••••••••2026', api_key_remark: 'Browser Mock key',
    tokens: { input_tokens: input, output_tokens: output, reasoning_tokens: reasoning, cache_read_tokens: cacheRead, cache_creation_tokens: 0, total_tokens: input + output },
  });

  const recentEvents = Array.from({ length: 18 }, (_, i) => {
    const failed = i === 5 || i === 13;
    const input = 12_400 + i * 2_850;
    const output = failed ? 0 : 3_200 + i * 410;
    return makeEvent(
      `mock-event-${i + 1}`, String(i + 1), isoHoursAgo(i < 5 ? (i + 1) / 450 : i / 2), 620 + i * 47, failed ? null : 180 + i * 9,
      i % 2 === 0 ? 'codex' : 'claude-code', i % 2 === 0 ? 'Codex' : 'Claude Code',
      ['openai-oauth', 'claude-oauth', 'gemini-api'][i % 3], ['mock-codex-1', 'mock-claude-1', 'mock-gemini-runtime'][i % 3],
      i % 3 === 2 ? 'api-key' : 'oauth', ['codex', 'claude-code', 'gemini-cli'][i % 3], `mock-request-${i + 1}`,
      models[i % 3], ['/v1/responses', '/v1/messages', '/v1/chat/completions'][i % 3],
      input, output, failed ? 0 : 960 + i * 110, i % 3 === 0 ? 4_200 : 0,
      {
        failed, canceled: i === 9, failure_status: failed ? 429 : 0,
        failure_body: i === 5 ? longError : failed ? 'Mock rate limit exceeded' : '',
        reasoning_effort: i < 3 ? 'medium' : i % 2 === 0 ? 'high' : 'medium',
        service_tier: i === 0 ? 'priority' : i === 1 ? 'fast' : i === 2 ? 'default' : 'auto',
        response_service_tier: i === 0 ? 'priority' : i === 1 ? 'fast' : 'default',
      },
    );
  });

  // [authIndex, provider, source, sourceDisplay, model, endpoint, hoursAgo, inputBase, outputBase]
  const windowSeeds: Array<[string, string, string, string, string, string, number[], number, number]> = [
    ['mock-codex-1', 'openai-oauth', 'codex', 'Codex', 'gpt-5.2-codex', '/v1/responses', [0.6, 1.4, 2.2, 4.8, 6.2, 7.1, 26, 54, 110, 148, 196], 148_000, 32_000],
    ['mock-claude-1', 'claude-oauth', 'claude-code', 'Claude Code', 'claude-sonnet-4-6', '/v1/messages', [0.4, 1.1, 1.8, 3.6, 5.8, 7.4, 30, 68, 124, 182], 112_000, 26_000],
    ['mock-codex-exhausted', 'openai-oauth', 'codex', 'Codex', 'gpt-5.2-codex', '/v1/responses', [0.3, 0.9, 1.7, 2.8, 3.5, 5.4, 6.9, 36, 84, 152, 210], 260_000, 58_000],
    ['mock-antigravity-team-with-a-long-account-name', 'antigravity', 'antigravity-cli', 'Antigravity CLI', 'gemini-3-pro', '/v1/chat/completions', [0.5, 1.5, 5.6, 42, 136], 94_000, 21_000],
    ['mock-antigravity-team-with-a-long-account-name', 'antigravity', 'antigravity-cli', 'Antigravity CLI', 'claude-sonnet-4-6', '/v1/messages', [0.7, 1.6, 6.1, 48, 142], 135_000, 29_000],
    ['mock-kimi-personal', 'kimi', 'kimi-code', 'Kimi Code', 'kimi-k2-5', '/v1/chat/completions', [0.8, 2.4, 6.5, 38, 130, 260], 88_000, 19_000],
    ['mock-xai-subscription', 'xai', 'grok-build', 'Grok Build', 'grok-code', '/v1/chat/completions', [1.2, 4.5, 28, 76, 168], 76_000, 18_000],
    ['mock-devin-team', 'devin', 'opencode', 'OpenCode', 'claude-sonnet-4-6', '/v1/messages', [1.0, 3.8, 14, 32, 92, 176], 92_000, 22_000],
    ['mock-devin-team', 'devin', 'opencode', 'OpenCode', 'deepseek-reasoner', '/v1/chat/completions', [3.2, 22], 64_000, 14_000],
  ];
  let nextId = recentEvents.length + 1;
  const historicalEvents = windowSeeds.flatMap(([authIndex, provider, source, sourceDisplay, model, endpoint, hoursAgo, inputBase, outputBase]) =>
    hoursAgo.map((hours, offset) => {
      const id = nextId++;
      const input = inputBase + offset * 14_500;
      const output = outputBase + offset * 3_200;
      return makeEvent(
        `mock-window-event-${id}`, String(id), isoHoursAgo(hours), 740 + offset * 55, 210 + offset * 12,
        source, sourceDisplay, provider, authIndex, 'oauth', source, `mock-window-req-${id}`, model, endpoint,
        input, output, Math.round(output * 0.25), Math.round(input * 0.35),
      );
    }),
  );
  return [...recentEvents, ...historicalEvents].sort((l, r) => Date.parse(r.timestamp) - Date.parse(l.timestamp));
}

function createAgentStatuses() {
  const ids = [
    ['claude-code', 'Claude Code'], ['claude-desktop', 'Claude Desktop'], ['codex', 'Codex'], ['opencode', 'OpenCode'],
    ['openclaw', 'OpenClaw'], ['hermes', 'Hermes Agent'], ['deepseek-harness', 'DeepSeek Harness'], ['zcode', 'ZCode'],
    ['workbuddy', 'WorkBuddy'], ['stepcode', 'StepCode'], ['antigravity-cli', 'Antigravity CLI'], ['copilot-cli', 'Copilot CLI'],
    ['vscode-copilot', 'VSCode Copilot'], ['kimi-code', 'Kimi Code'], ['grok-build', 'Grok Build'], ['omp', 'Oh My Pi'], ['pi', 'Pi'],
  ] as const;
  const claudeMappings = {
    opus: 'claude-opus-4-6', sonnet: 'claude-sonnet-4-6', haiku: 'claude-haiku-4-5', fable: 'claude-opus-4-6',
    fable1m: false, opus1m: false, sonnet1m: false, haiku1m: false, maxContextTokens: 200_000, autoCompactPct: 90,
    disableAutoCompact: false, manageDefaultModel: false, manageSubagentModel: false, startupModel: 'opus', subagentModel: '',
  };
  return ids.map(([id, name], index) => {
    const model = id.startsWith('claude') ? 'claude-sonnet-4-6' : 'gpt-5.2-codex';
    const configured = id !== 'openclaw';
    return {
      id, name, supportedPlatform: true, installed: configured, pluginInstalled: id === 'pi',
      launchTargets: id === 'codex' || id === 'opencode'
        ? [{ id: 'app', label: 'Desktop App', detail: 'Browser Mock desktop entry point' }, { id: 'cli', label: 'CLI', detail: 'Browser Mock command-line entry point' }]
        : [{ id: ['claude-desktop', 'vscode-copilot', 'stepcode'].includes(id) ? 'app' : 'cli', label: 'Launch', detail: 'Browser Mock launch target' }],
      version: `1.${index + 4}.0`, cliVersion: id === 'claude-desktop' || id === 'stepcode' ? null : `1.${index + 4}.0`,
      appVersion: id === 'claude-desktop' ? '0.12.8' : id === 'stepcode' ? '1.0.1' : null, pluginVersion: id === 'pi' ? '0.4.2' : null,
      configExists: true, configValid: true, configured, connectionState: configured ? 'configured' : 'not-configured',
      configurationSynchronized: true, currentModel: model, currentApiKey: 'mock-key-1',
      currentBaseUrl: id === 'antigravity-cli' && configured ? 'http://127.0.0.1:8317' : undefined,
      oauthConfiguration: id === 'codex', codexNativeOauth: false, codexOpenaiProvider: false, codexRemoteCompaction: false,
      modificationEnabled: configured, modificationState: configured ? 'applied' : 'unconfigured',
      backupAvailable: true, appliedModel: model,
      claudeCodeModelMappings: id === 'claude-code' ? clone(claudeMappings) : null,
      claudeDesktopModelMappings: id === 'claude-desktop' ? {
        ...clone(claudeMappings),
        desktopModels: [
          { id: 'claude-opus-5-cpa', alias: 'Claude Opus', model: 'claude-opus-4-6', enabled: true },
          { id: 'claude-sonnet-5-cpa', alias: 'Claude Sonnet', model: 'claude-sonnet-4-6', enabled: true },
          { id: 'claude-haiku-4-5-cpa', alias: 'Claude Haiku', model: 'claude-haiku-4-5', enabled: true },
        ],
      } : null,
      warnings: configured ? [] : ['Mock: configuration has not been applied'], error: null,
    };
  });
}

function createState(scenario: BrowserMockScenario) {
  const events = createUsageEvents();
  const authFiles: JsonObject[] = [
    {
      name: 'codex-personal.json', tags: ['personal'], provider: 'codex', type: 'codex', source: 'file',
      path: 'C:\\EasyCLIProxyAPI\\oauth\\codex-personal.json', auth_index: 'mock-codex-1', account_id: 'acct_mock_codex',
      email: 'codex.mock@example.com', status: 'active', disabled: false, priority: 0, success: 138, failed: 4,
      modtime: Date.now() - 20 * 60_000, excluded_models: [],
      recent_requests: Array.from({ length: 20 }, (_, i) => ({
        time: requestBucketRangeLabel(new Date(Date.now() - (19 - i) * 600_000)), success: 3 + i % 4, failed: i % 8 === 0 ? 1 : 0,
      })),
    },
    {
      name: 'claude-team.json', tags: ['team', 'production'], provider: 'claude', type: 'anthropic', source: 'file',
      path: 'C:\\EasyCLIProxyAPI\\oauth\\claude-team.json', auth_index: 'mock-claude-1', email: 'claude.mock@example.com',
      status: 'active', disabled: false, priority: 0, success: 92, failed: 1, modtime: Date.now() - 45 * 60_000, excluded_models: ['claude-legacy-*'],
    },
    ...createQuotaMockFiles(),
    { name: 'gemini-runtime', provider: 'gemini', type: 'gemini', source: 'runtime', runtime_only: true, auth_index: 'mock-gemini-runtime', disabled: false, success: 27, failed: 0 },
  ];
  const legacyProviderConfig: Record<ProviderSection, JsonObject[]> = {
    'interactions-api-key': [], 'vertex-api-key': [], 'xai-api-key': [], 'meta-api-key': [],
    'codex-api-key': [
      {
        name: 'Codex Direct', 'api-key': 'sk-mock-codex-direct', 'base-url': 'https://api.openai.com/v1', priority: 10,
        models: [{ name: 'gpt-5.2-codex', alias: 'codex-latest', thinking: { levels: ['low', 'medium', 'high', 'xhigh'] } }, { name: 'gpt-5.1-codex', thinking: { levels: ['low', 'medium', 'high'] } }],
      },
      { name: 'DeepSeek', 'api-key': 'sk-mock-deepseek', 'base-url': 'https://api.deepseek.com', priority: 20, models: [{ name: 'deepseek-chat' }, { name: 'deepseek-reasoner', thinking: { levels: ['high'] } }] },
    ],
    'claude-api-key': [{ name: 'Claude Direct', 'api-key': 'sk-ant-mock-claude', 'base-url': 'https://api.anthropic.com', models: [{ name: 'claude-opus-4-6' }, { name: 'claude-sonnet-4-6' }, { name: 'claude-haiku-4-5' }] }],
    'gemini-api-key': [{ name: 'Gemini AI Studio', 'api-key': 'AIza-mock-gemini', 'base-url': 'https://generativelanguage.googleapis.com', models: [{ name: 'gemini-3-pro' }, { name: 'gemini-3-flash' }] }],
    'openai-compatibility': [{
      name: 'Mock OpenAI Compatible', 'base-url': 'https://mock-provider.example.com/v1', priority: 30, disabled: false,
      'api-key-entries': [{ 'api-key': 'sk-mock-compatible-a', 'auth-index': 'mock-compatible-a' }, { 'api-key': 'sk-mock-compatible-b', 'auth-index': 'mock-compatible-b' }],
      models: [{ name: 'mock-large', alias: 'mock-default' }, { name: 'mock-fast' }],
    }],
  };
  const priceSeeds: Array<[string, number, number, number, number, boolean]> = [
    ['gpt-5.2-codex', 1.25, 10, 0.125, 0, false], ['claude-sonnet-4-6', 3, 15, 0.3, 3.75, true],
    ['gemini-3-pro', 1.25, 10, 0.3, 0, false], ['kimi-k2-5', 0.6, 2.5, 0.15, 0, false], ['grok-code', 0.2, 1.5, 0.05, 0, false],
    ['claude-opus-4-6', 5, 25, 0.5, 6.25, true], ['claude-haiku-4-5', 1, 5, 0.1, 1.25, true],
    ['gpt-5.1-codex', 1.25, 10, 0.125, 0, false], ['gemini-3-flash', 0.3, 2.5, 0.075, 0, false],
  ];
  return {
    scenario,
    managementSecretKey: 'webui-mock-preview-0123456789abcdef0123456789abcdef',
    coreStatus: createCoreStatus(scenario),
    guiSettings: { host: '127.0.0.1', port: 8317, runOnStartup: true, closeBehavior: 'ask' },
    coreConfig: {
      apiKeys: [{ apiKey: 'sk-browser-mock-2026', remark: 'Browser Mock key' }, { apiKey: 'sk-browser-demo-secondary', remark: 'Secondary demo key' }],
      debug: false, commercialMode: false, loggingToFile: true, logsMaxTotalSizeMb: 256, errorLogsMaxFiles: 10,
      usageStatisticsEnabled: true, redisUsageQueueRetentionSeconds: 3600, requestLog: false, pluginsEnabled: false,
      managementSecretConfigured: true, managementSecretIsLegacyDefault: false, managementSecretReadable: true,
      managementSecretMasked: 'we••••••ef' as string | null,
      host: '127.0.0.1', port: 8317, allowLan: false, routingStrategy: 'round-robin', proxyUrl: '', proxyOverride: false,
      routingSessionAffinity: true, routingSessionAffinityTtl: '30m', disableCooling: false,
      requestRetry: 3, maxRetryCredentials: 0, maxRetryInterval: 30, streamingBootstrapRetries: 0,
    },
    extendedConfig: {
      'config-version': 8,
      server: { host: '127.0.0.1', port: 8317, 'commercial-mode': false, tls: { enable: false, cert: '', key: '' } },
      management: { 'allow-remote': false, 'disable-control-panel': false },
      routing: { strategy: 'round-robin', 'session-affinity': true, 'session-affinity-ttl': '30m', retry: { 'request-retry': 3, 'max-retry-credentials': 0, 'max-retry-interval': 30 }, cooldown: { 'disable-cooling': false } },
      requests: { 'proxy-url': '', streaming: { 'bootstrap-retries': 0 } },
      observability: { logs: { debug: false, 'logging-to-file': true, 'logs-max-total-size-mb': 256, 'error-logs-max-files': 10 }, usage: { 'usage-statistics-enabled': true, 'redis-usage-queue-retention-seconds': 3600 } },
    } as JsonObject,
    softwareSettings: {
      closeBehavior: 'ask', autostartEnabled: false, startCoreOnLaunch: true, silentStartEnabled: false, defaultTerminal: 'auto',
      availableTerminals: [{ id: 'auto', label: 'Automatic selection' }, { id: 'windows-terminal', label: 'Windows Terminal' }, { id: 'powershell', label: 'PowerShell' }],
    },
    tlsSettings: { enabled: false, cert: '', key: '' },
    sensitiveWords: {
      antigravitySensitivePatternsReplace: [], devinSensitivePatternsReplace: [],
      antigravitySensitiveWords: ['internal-only', 'mock-secret'], devinSensitiveWords: ['private-repository'],
      antigravitySensitiveWordsReplace: { Codex: 'Assistant' } as Record<string, string>, devinSensitiveWordsReplace: {} as Record<string, string>,
    },
    appUpdateInfo: {
      currentVersion: '0.2.97', latestVersion: '0.3.0', updateAvailable: true,
      releaseUrl: 'https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest',
      releaseNotes: { 'zh-CN': '## Browser Mock 更新示例\n\n- 新增界面调试模式\n- 改进启动体验', en: '## Browser Mock release\n\n- Added UI mock mode' },
      skippedReleaseNotes: [{ version: '0.2.98', releaseNotes: { 'zh-CN': '## 修复\n\n- 改进版本检查的稳定性', en: '## Fixed\n\n- Improved update check reliability' } }],
      publishedAt: isoHoursAgo(18), autoUpdateSupported: true, preserveCoreSupported: true,
      downloadUrl: 'https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v0.3.0/EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip',
      downloadFileName: 'EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip', downloadSizeBytes: 48 * 1024 * 1024, unsupportedReason: null,
    } as AppUpdateInfo,
    appUpdateTask: { running: false, cancellable: false, phase: 'idle', targetVersion: null, downloadedBytes: 0, totalBytes: null, percent: null, message: null },
    coreLatest: { version: '7.3.16', assetName: 'CLIProxyAPI_7.3.16_windows_amd64.zip' },
    coreVersions: ['7.3.16', '7.3.15', '7.3.14'].map((version) => ({ version, assetName: `CLIProxyAPI_${version}_windows_amd64.zip`, prerelease: false })),
    coreInstallTask: { running: false, cancellable: false, phase: 'idle', downloaded: 0, total: null, percent: null, message: null, result: null },
    versionSource: { source: 'github', gitcodeAvailable: true, customMirrors: ['https://gh-proxy.example.com/'] },
    autoUpdate: { settings: { ...defaultAutoUpdateSettings }, phase: 'disabled', target: null, version: null, error: null } as AutoUpdateStatus,
    providerConfig: Object.fromEntries(PROVIDER_SECTIONS.map((s) => [s, scenario === 'empty' ? [] : groupProviderRecords(s, legacyProviderConfig[s])])) as Record<ProviderSection, JsonObject[]>,
    authFiles: scenario === 'empty' ? [] : authFiles,
    quotaApiCall: createQuotaMock(),
    oauthExcludedModels: { codex: [], claude: ['claude-legacy-*'], gemini: [] } as Record<string, string[]>,
    oauthSessions: new Map<string, string>(),
    usageEvents: events,
    usageBundledPrices: priceSeeds.map(([model, prompt, completion, cacheRead, cacheCreation, cacheCreationConfigured]): ModelPrice => ({
      model, prompt, completion, cacheRead, cacheCreation, promptConfigured: true, completionConfigured: true,
      cacheReadConfigured: true, cacheCreationConfigured, source: 'builtin', sourceModelId: model, updatedAtMs: Date.now(),
    })),
    usagePrices: [] as ModelPrice[],
    usageStorage: { maxDatabaseSizeMb: 512, databaseSizeBytes: 84 * 1024 * 1024, totalRecords: events.length, deletedRecords: 0 },
    agentStatuses: createAgentStatuses(),
    deepSeekStatus: { running: false, pid: null as number | null, mode: null as string | null },
    thinkingAliases: [{ position: { section: 'oauth-model-alias', providerIndex: null, modelIndex: 0 }, sourceModel: 'gpt-5.2-codex', alias: 'codex-high', effort: 'high' as string | null, provider: 'Codex OAuth', kind: 'codex-oauth', oauthChannel: 'codex' as string | null }],
    speedAliases: [{ position: { section: 'oauth-model-alias', providerIndex: null, modelIndex: 0 }, sourceModel: 'gpt-5.2-codex', alias: 'codex-fast', serviceTier: 'priority', provider: 'Codex OAuth', kind: 'codex-oauth', oauthChannel: 'codex' as string | null }],
    aliasSources: [
      { id: 'codex:gpt-5.2-codex', model: 'gpt-5.2-codex', displayName: 'GPT-5.2 Codex', provider: 'Codex OAuth', kind: 'codex-oauth', protocol: 'openai', reasoningLevels: ['low', 'medium', 'high', 'xhigh'] },
      { id: 'claude:claude-sonnet-4-6', model: 'claude-sonnet-4-6', displayName: 'Claude Sonnet 4.6', provider: 'Claude OAuth', kind: 'claude-oauth', protocol: 'anthropic', reasoningLevels: ['low', 'medium', 'high'] },
    ],
    codexSubagents: { enabled: true, maxConcurrentThreadsPerSession: 4, defaultSubagentModel: null, defaultSubagentReasoningEffort: 'medium', interruptMessage: true },
    codexCatalog: {
      defaultAutoReviewModel: null as string | null, revision: 'mock-catalog-r1', defaultOrder: ['gpt-5.2-codex', 'gpt-5.1-codex'],
      models: ['gpt-5.2-codex', 'gpt-5.1-codex', 'gpt-5.1-codex-mini'].map((slug) => {
        const configuration = {
          display_name: slug === 'gpt-5.2-codex' ? 'GPT-5.2 Codex' : slug === 'gpt-5.1-codex' ? 'GPT-5.1 Codex' : slug,
          description: 'Browser Mock model catalog', context_window: 272_000, max_context_window: 400_000,
          effective_context_window_percent: 90, auto_compact_token_limit: 244_800, default_reasoning_level: 'medium',
          supported_reasoning_levels: ['low', 'medium', 'high', 'xhigh'].map((effort) => ({ effort, description: `${effort} reasoning effort` })),
          input_modalities: ['text', 'image'], visibility: 'list', supports_parallel_tool_calls: true,
          supports_search_tool: true, multi_agent_version: 'v2', base_instructions: 'You are Codex, a coding assistant.',
        };
        return { slug, hasOfficialTemplate: true, contextSource: 'template', customized: false, configuration, defaults: clone(configuration) };
      }),
    },
    harnessCatalog: {
      revision: 'mock-harness-r1', baseUrl: 'http://127.0.0.1:8317/v1', defaultModel: 'deepseek-chat', configured: true,
      provider: { api: 'openai-completions', defaultContextWindow: 64_000 },
      models: [
        { id: 'deepseek-chat', defaults: { name: 'DeepSeek Chat', input: ['text'], contextWindow: 64_000, maxTokens: 8_192 }, configuration: {} },
        { id: 'deepseek-reasoner', defaults: { name: 'DeepSeek Reasoner', input: ['text'], contextWindow: 64_000, maxTokens: 16_384 }, configuration: { reasoningEfforts: { high: 'high' } } },
      ],
    },
    codexSessionContexts: {} as Record<string, MockCodexSessionContext>,
    codexSessions: [
      { id: 'mock-session-1', title: 'Implement Browser Mock', cwd: 'E:\\projects\\mock-demo', modelProvider: 'cpa-gui', archived: false, updatedAtMs: Date.now() - 20 * 60_000, databasePath: 'C:\\Users\\Mock\\.codex\\state.sqlite' },
      { id: 'mock-session-2', title: 'Learn TypeScript types', cwd: 'E:\\projects\\typescript-study', modelProvider: 'openai', archived: false, updatedAtMs: Date.now() - 3 * 3_600_000, databasePath: 'C:\\Users\\Mock\\.codex\\state.sqlite' },
      { id: 'mock-session-3', title: 'Review legacy UI', cwd: 'E:\\projects\\legacy-ui', modelProvider: 'cpa-gui', archived: true, updatedAtMs: Date.now() - 72 * 3_600_000, databasePath: 'C:\\Users\\Mock\\.codex\\state.sqlite' },
    ],
  };
}

type MockCodexSessionMessage = { id: string; lineNumber: number; role: string; timestamp: string; content: string; rawType: string; model: string; callId: string | null };
type MockCodexSessionContext = {
  id: string; title: string; cwd: string; modelProvider: string; model: string; archived: boolean; updatedAtMs: number;
  rolloutPath: string; databasePath: string; messages: MockCodexSessionMessage[];
  stats: { totalLines: number; messageCount: number; userMessageCount: number; assistantMessageCount: number; toolCount: number; fileSizeBytes: number };
  rawJsonlAvailable: boolean; rolloutSha256: string; rawJsonl: string;
};

function mockSessionRawJsonl(ctx: MockCodexSessionContext): string {
  const lines = [
    JSON.stringify({ type: 'session_meta', payload: { id: ctx.id, title: ctx.title, cwd: ctx.cwd, model_provider: ctx.modelProvider } }),
    JSON.stringify({ type: 'turn_context', payload: { model: ctx.model, cwd: ctx.cwd } }),
    ...ctx.messages.map((m) => JSON.stringify({
      type: 'response_item',
      payload: m.role === 'tool'
        ? { type: 'function_call', name: 'exec_command', arguments: m.content, call_id: m.callId }
        : { type: 'message', role: m.role, content: [{ type: m.role === 'assistant' ? 'output_text' : 'input_text', text: m.content }] },
    })),
  ];
  return `${lines.join('\n')}\n`;
}

function mockSessionStats(ctx: MockCodexSessionContext) {
  const byRole = (role: string) => ctx.messages.filter((m) => m.role === role).length;
  return {
    totalLines: ctx.rawJsonl.split('\n').filter((line) => line.trim().length > 0).length,
    messageCount: ctx.messages.filter((m) => m.role !== 'tool').length,
    userMessageCount: byRole('user'), assistantMessageCount: byRole('assistant'), toolCount: byRole('tool'),
    fileSizeBytes: new TextEncoder().encode(ctx.rawJsonl).length,
  };
}

function mockSessionContext(state: BrowserMockState, sessionId: string): MockCodexSessionContext {
  const cached = state.codexSessionContexts[sessionId];
  if (cached) return cached;
  const session = state.codexSessions.find((item) => item.id === sessionId);
  const seedMessages: Array<[string, number, string, number, string, string | null]> = [
    ['msg-2', 2, 'user', 3_600_000, 'Hello Codex, can you help me refactor the database module?', null],
    ['msg-3', 3, 'assistant', 3_500_000, 'Sure, I will inspect the current database schema and transactions first.', null],
    ['tool-4', 4, 'tool', 3_400_000, 'exec_command(cmd="Get-ChildItem -Directory")', 'mock-call-1'],
  ];
  const ctx: MockCodexSessionContext = {
    id: sessionId, title: session?.title ?? 'Mock Session Title', cwd: session?.cwd ?? 'C:\\Workspace\\project',
    modelProvider: session?.modelProvider ?? 'cpa-gui', model: 'deepseek-v4.1', archived: session?.archived ?? false,
    updatedAtMs: session?.updatedAtMs ?? Date.now(), rolloutPath: `C:\\Users\\Mock\\.codex\\sessions\\rollout-${sessionId}.jsonl`,
    databasePath: session?.databasePath ?? 'C:\\Users\\Mock\\.codex\\state.sqlite',
    messages: seedMessages.map(([id, lineNumber, role, agoMs, content, callId]) => ({
      id, lineNumber, role, timestamp: new Date(Date.now() - agoMs).toISOString(), content, rawType: 'response_item', model: 'deepseek-v4.1', callId,
    })),
    stats: { totalLines: 0, messageCount: 0, userMessageCount: 0, assistantMessageCount: 0, toolCount: 0, fileSizeBytes: 0 },
    rawJsonlAvailable: true, rolloutSha256: '0'.repeat(64), rawJsonl: '',
  };
  ctx.rawJsonl = mockSessionRawJsonl(ctx);
  ctx.stats = mockSessionStats(ctx);
  return (state.codexSessionContexts[sessionId] = ctx);
}

const findAuthFile = (state: BrowserMockState, name: string) => state.authFiles.find((file) => file.name === name);
const mockModelDefinitions = () => ({
  models: [
    { id: 'gpt-5.2-codex', display_name: 'GPT-5.2 Codex' }, { id: 'claude-sonnet-4-6', display_name: 'Claude Sonnet 4.6' },
    { id: 'gemini-3-pro', display_name: 'Gemini 3 Pro' }, { id: 'deepseek-chat', display_name: 'DeepSeek Chat' },
  ],
});

function mockApiCall(state: BrowserMockState, body: JsonObject) {
  const quota = state.quotaApiCall(body);
  if (quota) return quota;
  const url = readString(body.url).toLowerCase();
  if (url.includes('/models')) {
    return { status_code: 200, body: { data: [{ id: 'mock-large', display_name: 'Mock Large' }, { id: 'mock-fast', display_name: 'Mock Fast' }, { id: 'mock-reasoner', display_name: 'Mock Reasoner' }] } };
  }
  if (!/\/(chat\/completions|responses|messages)(\?|$)/.test(url)) {
    throw new Error(`Browser Mock upstream request not implemented: ${readString(body.method)} ${readString(body.url)}`);
  }
  return { status_code: 200, body: { id: 'mock-response', choices: [{ message: { content: 'Browser Mock response' } }], content: [{ type: 'text', text: 'Browser Mock response' }] } };
}

const ROUTING_SUBPATH_MAP: Record<string, string> = {
  strategy: 'routingStrategy', 'session-affinity': 'routingSessionAffinity', 'session-affinity-ttl': 'routingSessionAffinityTtl',
  'retry/request-retry': 'requestRetry', 'retry/max-retry-credentials': 'maxRetryCredentials',
  'retry/max-retry-interval': 'maxRetryInterval', 'cooldown/disable-cooling': 'disableCooling',
};

function managementResponse(state: BrowserMockState, payload: JsonObject) {
  const request = asObject(payload.request);
  const method = readString(request.method).toUpperCase();
  const path = readString(request.path);
  const query = asObject(request.query);
  const body = request.body;
  const okV8 = { status: 'ok', 'config-version': 8 };
  const apiKeysMap = () => Object.fromEntries(PROVIDER_SECTIONS.map((s) => [v8ProviderName(s), clone(state.providerConfig[s])]));

  if (method === 'GET' && path === '/config') return { ...clone(state.extendedConfig), 'config-version': 8, 'api-keys': apiKeysMap() };
  if (method === 'GET' && path === '/config/api-keys') return apiKeysMap();
  const legacySection = PROVIDER_SECTIONS.find((s) => path === `/${s}`);
  if (method === 'GET' && legacySection) {
    return state.providerConfig[legacySection].flatMap(({ keys, ...shared }) =>
      legacySection === 'openai-compatibility' ? [{ ...clone(shared), 'api-key-entries': clone(keys) }] : asArray(keys).map((k) => ({ ...clone(shared), ...clone(asObject(k)) })),
    );
  }
  const v8Section = PROVIDER_SECTIONS.find((s) => path === `/config/api-keys/${v8ProviderName(s)}`);
  if (v8Section) {
    if (method === 'GET') return clone(state.providerConfig[v8Section]);
    if (method === 'PUT') { state.providerConfig[v8Section] = asArray(body).map((item) => clone(asObject(item))); return okV8; }
  }
  if (method === 'GET' && path === '/credentials') return { files: clone(state.authFiles).map(({ tags, ...file }) => file), observed_at: new Date().toISOString() };
  if (method === 'GET' && path === '/credentials/download') {
    const file = findAuthFile(state, readString(query.name));
    if (!file) throw new Error(`Browser Mock credential not found: ${readString(query.name)}`);
    return clone(file);
  }
  if (method === 'GET' && (path === '/credentials/models' || path.startsWith('/routing/model-definitions/'))) return mockModelDefinitions();
  if (method === 'POST' && path === '/models/refresh') return { ok: true, status: 'ok', changed_providers: [], catalog: [], codex_catalog: [], devin_catalog: [], sources: [], catalogs: [] };
  if (method === 'GET' && path === '/config/routing') {
    const cooldown = asObject(asObject(state.extendedConfig.routing).cooldown);
    const c = state.coreConfig;
    return {
      strategy: c.routingStrategy, 'session-affinity': c.routingSessionAffinity, 'session-affinity-ttl': c.routingSessionAffinityTtl,
      retry: { 'request-retry': c.requestRetry, 'max-retry-credentials': c.maxRetryCredentials, 'max-retry-interval': c.maxRetryInterval },
      cooldown: { 'disable-cooling': c.disableCooling, 'transient-error-cooldown-seconds': typeof cooldown['transient-error-cooldown-seconds'] === 'number' ? cooldown['transient-error-cooldown-seconds'] : -1 },
    };
  }
  if (method === 'PUT' && path.startsWith('/config/routing/')) {
    const subPath = path.slice('/config/routing/'.length);
    if (ROUTING_SUBPATH_MAP[subPath]) updateCoreConfig(state, { settings: { [ROUTING_SUBPATH_MAP[subPath]]: body } });
    else state.extendedConfig = applyTemplateChanges(state.extendedConfig, [{ path: ['routing', ...subPath.split('/')], value: body, remove: false, expected: null, expectedExists: false }]);
    return okV8;
  }
  if (path === '/config/oauth/excluded-models') {
    if (method === 'GET') return clone(state.oauthExcludedModels);
    if (method === 'PUT') { state.oauthExcludedModels = clone(asObject(body)) as Record<string, string[]>; return okV8; }
  }
  if (method === 'PATCH' && (path === '/credentials/fields' || path === '/credentials/status')) {
    const patch = asObject(body);
    const file = findAuthFile(state, readString(patch.name));
    if (!file) throw new Error(`Browser Mock credential not found: ${readString(patch.name)}`);
    Object.assign(file, clone(patch));
    if (Object.prototype.hasOwnProperty.call(patch, 'tags')) file.tags = normalizeAuthFileTags(patch.tags);
    return { status: 'ok' };
  }
  if (method === 'POST' && path === '/routing/cooldown/reset') {
    const authIndex = readString(asObject(body).auth_index);
    const file = state.authFiles.find((f) => f.auth_index === authIndex);
    if (!file) throw new Error(`Browser Mock credential not found: ${authIndex}`);
    const models = asArray(file.cooldowns).map((item) => readString(asObject(item).model_key)).filter(Boolean);
    file.cooldowns = [];
    return { status: 'ok', auth_index: authIndex, models };
  }
  if (method === 'DELETE' && path === '/credentials') {
    const index = state.authFiles.findIndex((file) => file.name === query.name);
    if (index < 0) throw new Error(`Browser Mock credential not found: ${readString(query.name)}`);
    state.authFiles.splice(index, 1);
    return null;
  }
  if (method === 'POST' && path === '/requests/api-call') return mockApiCall(state, asObject(body));
  if (method === 'DELETE' && path === '/oauth/session') { state.oauthSessions.delete(readString(query.state)); return null; }
  throw new Error(`Browser Mock management request not implemented: ${method} ${path}`);
}

const CORE_CONFIG_PATHS: Record<string, string> = {
  debug: 'observability.logs.debug', commercialMode: 'server.commercial-mode', loggingToFile: 'observability.logs.logging-to-file',
  logsMaxTotalSizeMb: 'observability.logs.logs-max-total-size-mb', errorLogsMaxFiles: 'observability.logs.error-logs-max-files',
  usageStatisticsEnabled: 'observability.usage.usage-statistics-enabled', redisUsageQueueRetentionSeconds: 'observability.usage.redis-usage-queue-retention-seconds',
  requestLog: 'observability.logs.request-log', pluginsEnabled: 'plugins.enabled', host: 'server.host', port: 'server.port',
  routingStrategy: 'routing.strategy', proxyUrl: 'requests.proxy-url', routingSessionAffinity: 'routing.session-affinity',
  routingSessionAffinityTtl: 'routing.session-affinity-ttl', disableCooling: 'routing.cooldown.disable-cooling',
  requestRetry: 'routing.retry.request-retry', maxRetryCredentials: 'routing.retry.max-retry-credentials',
  maxRetryInterval: 'routing.retry.max-retry-interval', streamingBootstrapRetries: 'requests.streaming.bootstrap-retries',
};

function updateCoreConfig(state: BrowserMockState, payload: JsonObject) {
  const settings = asObject(payload.settings);
  Object.assign(state.coreConfig, settings);
  const changes: TemplateConfigChange[] = Object.entries(settings).flatMap(([key, value]) =>
    CORE_CONFIG_PATHS[key] ? [{ path: CORE_CONFIG_PATHS[key].split('.'), value, remove: false, expected: null, expectedExists: false }] : [],
  );
  state.extendedConfig = applyTemplateChanges(state.extendedConfig, changes);
  state.guiSettings.host = state.coreConfig.host;
  state.guiSettings.port = state.coreConfig.port;
  const host = state.coreConfig.host.trim().replace(/^\[|\]$/g, '').toLowerCase();
  state.coreConfig.allowLan = Boolean(host) && !['127.0.0.1', 'localhost', '::1'].includes(host);
  return clone(state.coreConfig);
}

const createActionResult = (payload: JsonObject) => ({
  outcome: 'updated', enabled: true, model: readString(payload.model) || 'gpt-5.2-codex',
  changedFiles: ['C:\\Users\\Mock\\.config\\agent\\settings.json'], conflictFiles: [],
});

const ERROR_SCENARIO_COMMANDS = new Set([
  'get_core_status', 'get_gui_settings', 'get_core_config_settings', 'get_extended_core_config',
  'check_app_update', 'check_latest_core',
  'management_request', 'get_usage_overview', 'get_core_models', 'core_health_probe', 'cancel_health_probes', 'get_agent_config_statuses',
]);

const MOCK_AGENT_SOURCES = ['claude', 'codex', 'mcode', 'opencode', 'omp', 'pi', 'copilot', 'gemini', 'antigravity', 'kimi', 'workbuddy', 'codebuddy', 'dsh', 'grokbuild', 'zcode', 'stepcode'];
const COUNTER_KEYS = ['inputTokens', 'outputTokens', 'cacheReadTokens', 'cacheCreationTokens', 'reasoningTokens', 'totalTokens', 'costUSD', 'samples'] as const;
type MockAgentCounter = Record<(typeof COUNTER_KEYS)[number], number>;
const emptyMockCounter = (): MockAgentCounter => ({ inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, reasoningTokens: 0, totalTokens: 0, costUSD: 0, samples: 0 });
const addMockCounter = (target: MockAgentCounter, value: MockAgentCounter) => { for (const k of COUNTER_KEYS) target[k] += value[k]; };
const scaleMockCounter = (c: MockAgentCounter, factor: number): MockAgentCounter => ({
  inputTokens: Math.round(c.inputTokens * factor), outputTokens: Math.round(c.outputTokens * factor),
  cacheReadTokens: Math.round(c.cacheReadTokens * factor), cacheCreationTokens: Math.round(c.cacheCreationTokens * factor),
  reasoningTokens: Math.round(c.reasoningTokens * factor), totalTokens: Math.round(c.totalTokens * factor),
  costUSD: c.costUSD * factor, samples: Math.round(c.samples * factor),
});

function mockAgentUsageReport(range: string, selected: string[], groupBy: string, granularity: string, cleared: boolean, customStart = '', customEnd = '') {
  const generatedAt = new Date().toISOString();
  const now = new Date();
  const pad = (v: number) => String(v).padStart(2, '0');
  const dayKey = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const historyDays = 120;
  const dayOffset = (v: string) => Math.round((today.getTime() - new Date(`${v}T00:00:00`).getTime()) / 86_400_000);
  const customEndOffset = /^\d{4}-\d{2}-\d{2}$/.test(customEnd) ? Math.max(0, dayOffset(customEnd)) : 0;
  const customSpan = /^\d{4}-\d{2}-\d{2}$/.test(customStart) ? Math.max(1, dayOffset(customStart) - customEndOffset + 1) : 1;
  const endOffset = range === 'custom' ? customEndOffset : 0;
  const span = range === 'today' ? 1 : range === '7d' ? 7 : range === '30d' ? 30 : range === 'custom' ? customSpan : historyDays;
  const hourAllowed = range !== 'all' && endOffset + span <= 30;
  const kind = granularity === 'hour' && hourAllowed ? 'hour'
    : granularity === 'hour' || granularity === 'day' ? 'day'
      : granularity === 'week' || granularity === 'month' ? granularity
        : (range === 'today' || (range === 'custom' && span === 1 && hourAllowed)) ? 'hour' : span > 92 ? 'week' : 'day';
  const end = new Date(today); end.setDate(end.getDate() - endOffset);
  const start = new Date(end); start.setDate(start.getDate() - (span - 1));
  const bucketOf = (d: Date, hour: number) => {
    if (kind === 'hour') return `${dayKey(d)}T${pad(hour)}`;
    if (kind === 'month') return dayKey(d).slice(0, 7);
    if (kind === 'week') { const m = new Date(d); m.setDate(m.getDate() - ((m.getDay() + 6) % 7)); return dayKey(m); }
    return dayKey(d);
  };
  const inWindow = (d: Date, hour: number) => range !== 'today' || (dayKey(d) === dayKey(today) && hour <= now.getHours());
  const report = {
    schemaVersion: 2, generatedAt, lastSyncAt: cleared ? '' : generatedAt, syncing: false, bucket: kind,
    rangeStart: dayKey(start), rangeEnd: dayKey(end), totals: { ...emptyMockCounter(), days: 0 },
    previous: range === 'all' || cleared ? null : { totalTokens: 0, costUSD: 0 },
    sources: [] as Record<string, unknown>[], timeline: [] as Record<string, unknown>[],
    calendar: [] as { date: string; totalTokens: number; costUSD: number }[],
    hourly: [] as { weekday: number; hour: number; totalTokens: number; samples: number }[],
  };
  const timeline = new Map<string, MockAgentCounter>();
  for (let offset = 0; offset < span; offset += 1) {
    const date = new Date(start); date.setDate(date.getDate() + offset);
    for (let hour = 0; hour < 24; hour += 1) {
      if (inWindow(date, hour) && (kind === 'hour' || hour === 0)) timeline.set(bucketOf(date, hour), emptyMockCounter());
      if (kind === 'hour' && dayKey(date) === dayKey(today) && hour >= now.getHours()) break;
    }
  }
  const finish = () => ({ ...report, timeline: [...timeline.entries()].sort(([l], [r]) => l.localeCompare(r)).map(([bucket, counter]) => ({ bucket, ...counter })) });
  const emptySource = (source: string, status = 'empty') => ({ source, status, archivedAt: '', error: '', totals: { ...emptyMockCounter(), days: 0 }, models: [], series: [] });
  if (cleared) { report.sources = MOCK_AGENT_SOURCES.map((s) => emptySource(s)); return finish(); }

  const profiles = [
    { source: 'claude', models: ['claude-opus-4-1', 'claude-sonnet-4-5'], base: 260_000, rate: 0.0000062, status: 'ok', idle: [2, 9] },
    { source: 'codex', models: ['gpt-5.2-codex', 'gpt-5'], base: 150_000, rate: 0.0000042, status: 'ok', idle: [3, 4, 11] },
    { source: 'pi', models: ['deepseek-v4.1-flash'], base: 52_000, rate: 0, status: 'archived', idle: [0, 1, 5] },
    { source: 'stepcode', models: ['step-5'], base: 42_000, rate: 0, status: 'ok', idle: [1, 5] },
  ];
  const included = (s: string) => selected.length === 0 || selected.includes(s);
  const calendar = new Map<string, MockAgentCounter>();
  const activeDays = new Set<string>();
  const hourWeights = Array.from({ length: 24 }, (_, h) => Math.max(0, Math.sin(((h - 7) / 16) * Math.PI)));
  const weightSum = hourWeights.reduce((sum, v) => sum + v, 0);
  const sample = (p: typeof profiles[number], offsetFromToday: number) => {
    const c = emptyMockCounter();
    if (p.idle.includes(offsetFromToday % 13)) return c;
    const wave = 0.55 + 0.45 * Math.sin((offsetFromToday + p.base % 7) / 2.4);
    c.inputTokens = Math.round(p.base * wave);
    c.outputTokens = Math.round(c.inputTokens * 0.22);
    c.cacheReadTokens = Math.round(c.inputTokens * 1.8);
    c.cacheCreationTokens = Math.round(c.inputTokens * 0.16);
    c.reasoningTokens = Math.round(c.outputTokens * 0.3);
    c.totalTokens = c.inputTokens + c.outputTokens + c.cacheReadTokens + c.cacheCreationTokens;
    c.costUSD = Number((c.totalTokens * p.rate).toFixed(4));
    c.samples = Math.round(6 + wave * 18);
    return c;
  };
  const cells = new Map<string, { totalTokens: number; samples: number }>();
  const addToMap = (map: Map<string, MockAgentCounter>, key: string, value: MockAgentCounter) => {
    const cur = map.get(key) ?? emptyMockCounter();
    addMockCounter(cur, value);
    map.set(key, cur);
  };

  for (const profile of profiles) {
    const totals = emptyMockCounter();
    const days = new Set<string>();
    const sourceBuckets = new Map<string, MockAgentCounter>();
    const isIncluded = included(profile.source);
    for (let offset = 0; offset < span; offset += 1) {
      const date = new Date(start); date.setDate(date.getDate() + offset);
      const daily = sample(profile, endOffset + span - 1 - offset);
      if (!daily.totalTokens) continue;
      for (let hour = 0; hour < 24; hour += 1) {
        if (!hourWeights[hour] || !inWindow(date, hour) || (dayKey(date) === dayKey(today) && hour > now.getHours())) continue;
        const counter = scaleMockCounter(daily, hourWeights[hour] / weightSum);
        addMockCounter(totals, counter); days.add(dayKey(date));
        if (!isIncluded) continue;
        const bucket = bucketOf(date, hour);
        addToMap(sourceBuckets, bucket, counter);
        addToMap(timeline, bucket, counter);
        addMockCounter(report.totals, counter);
        activeDays.add(dayKey(date));
      }
    }
    for (let fromToday = 0; isIncluded && fromToday < historyDays; fromToday += 1) {
      const date = new Date(today); date.setDate(date.getDate() - fromToday);
      const daily = sample(profile, fromToday);
      if (!daily.totalTokens) continue;
      addToMap(calendar, dayKey(date), daily);
      for (let hour = 0; fromToday < 30 && hour < 24; hour += 1) {
        if (!hourWeights[hour]) continue;
        const counter = scaleMockCounter(daily, hourWeights[hour] / weightSum);
        const key = `${(date.getDay() + 6) % 7}-${hour}`;
        const cell = cells.get(key) ?? { totalTokens: 0, samples: 0 };
        cell.totalTokens += counter.totalTokens; cell.samples += counter.samples;
        cells.set(key, cell);
      }
    }
    if (report.previous && isIncluded) {
      for (let offset = 0; offset < (range === 'today' ? 1 : span); offset += 1) {
        const prev = sample(profile, endOffset + span + offset);
        const f = range === 'today' ? 0.6 : 1;
        report.previous.totalTokens += range === 'today' ? Math.round(prev.totalTokens * f) : prev.totalTokens;
        report.previous.costUSD += prev.costUSD * f;
      }
    }
    const shares = profile.models.map((_, i) => profile.models.length === 1 ? 1 : i === 0 ? 0.72 : 0.28);
    const priced = profile.rate > 0;
    report.sources.push({
      source: profile.source, status: profile.status, error: '', totals: { ...totals, days: days.size },
      archivedAt: profile.status === 'archived' ? new Date(today.getTime() - 86_400_000 * 21).toISOString() : '',
      models: isIncluded && totals.totalTokens > 0 ? profile.models.map((model, i) => ({
        model, inputTokens: Math.round(totals.inputTokens * shares[i]), outputTokens: Math.round(totals.outputTokens * shares[i]),
        cacheCreationTokens: Math.round(totals.cacheCreationTokens * shares[i]), cacheReadTokens: Math.round(totals.cacheReadTokens * shares[i]),
        reasoningOutputTokens: Math.round(totals.reasoningTokens * shares[i]), totalTokens: Math.round(totals.totalTokens * shares[i]),
        costUSD: Number((totals.costUSD * shares[i]).toFixed(4)), priced,
        prompt: priced ? 3 : null, completion: priced ? 15 : null, cacheRead: priced ? 0.3 : null, cacheCreation: priced ? 3.75 : null, days: days.size,
      })) : [],
      series: [...sourceBuckets.entries()].sort(([l], [r]) => l.localeCompare(r)).flatMap(([bucket, counter]) =>
        groupBy === 'model' ? profile.models.map((model, i) => ({ bucket: `${bucket}|${model}`, ...scaleMockCounter(counter, shares[i]) })) : [{ bucket, ...counter }],
      ),
    });
  }
  for (const s of MOCK_AGENT_SOURCES) if (!report.sources.some((e) => e.source === s)) report.sources.push(emptySource(s, s === 'opencode' ? 'ok' : 'empty'));
  report.calendar = [...calendar.entries()].sort(([l], [r]) => l.localeCompare(r)).map(([date, c]) => ({ date, totalTokens: c.totalTokens, costUSD: c.costUSD }));
  report.hourly = [...cells.entries()].map(([key, cell]) => { const [weekday, hour] = key.split('-').map(Number); return { weekday, hour, ...cell }; });
  report.totals.days = activeDays.size;
  return finish();
}

const ACP_POOL_LIMITS: Array<[keyof AcpPoolSettings, number, number, string]> = [
  ['maxGlobalConcurrency', 1, 128, 'ACP global max concurrency must be between 1 and 128'],
  ['maxLiveSessions', 4, 256, 'ACP max live sessions must be between 4 and 256'],
  ['queueWaitMs', 0, 60000, 'ACP queue wait timeout must be between 0 and 60000 ms'],
  ['maxFailoverAttempts', 0, 8, 'ACP failover attempts must be between 0 and 8'],
  ['cooldownBaseSecs', 5, 3600, 'ACP cooldown base must be between 5 and 3600 seconds'],
];

const AGENT_MODELS = [
  { name: 'gpt-5.2-codex', alias: 'codex-latest', displayName: 'GPT-5.2 Codex', isAlias: true, contextWindow: 272_000, inputModalities: ['text', 'image'] },
  { name: 'claude-opus-4-6', displayName: 'Claude Opus 4.6', contextWindow: 200_000, inputModalities: ['text', 'image'] },
  { name: 'claude-sonnet-4-6', displayName: 'Claude Sonnet 4.6', contextWindow: 200_000, inputModalities: ['text', 'image'] },
  { name: 'claude-haiku-4-5', displayName: 'Claude Haiku 4.5', contextWindow: 200_000, inputModalities: ['text', 'image'] },
  { name: 'gemini-3-pro', displayName: 'Gemini 3 Pro', contextWindow: 1_000_000, inputModalities: ['text', 'image'] },
  { name: 'deepseek-chat', displayName: 'DeepSeek Chat', contextWindow: 64_000, inputModalities: ['text'] },
];

const BRIDGE_ROOT = 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge';
const bridgeDiagnostics = (cataloguePreview: unknown[] = []) => ({
  inventoryPath: `${BRIDGE_ROOT}\\diagnostics\\cloud-request-inventory.json`,
  callsPath: `${BRIDGE_ROOT}\\diagnostics\\external-calls.jsonl`,
  updatedAt: null, totalRequests: 0, externalRequests: 0, promptTokens: 0, cachedTokens: 0, cacheHitRate: 0, recentCalls: [], cataloguePreview,
});

export function createBrowserMockRuntime(
  scenario: BrowserMockScenario,
  emitEvent: EmitMockEvent = () => {},
  delayMs = 0,
  pluginPages = 0,
  onPluginWebview?: (state: PluginWebviewMockState) => void,
  networkOptions?: BrowserMockNetworkOptions,
): BrowserMockRuntime {
  const claudePromptEditors = new Map<string, { overridesEnabled?: boolean | null }>();
  const state = createState(scenario);
  if (networkOptions?.host !== undefined) updateCoreConfig(state, { settings: { host: networkOptions.host } });
  const mockLanIpv4 = networkOptions && 'lanIp' in networkOptions ? networkOptions.lanIp : '192.168.100.100';

  const acp: AcpStatus = {
    executable: 'C:/Users/demo/AppData/Local/agy/bin/agy.exe', profile: 'C:/ECPA/acp/antigravity',
    authenticated: false, busy: false, operation: '', models: [], selectedModel: '', error: null, latestProbe: null,
    upstreamEnabled: false, upstreamUrl: null, accounts: [{ id: 'default', label: 'Default', email: null, saved: false }],
    activeAccount: 'default', poolSettings: clone(DEFAULT_ACP_POOL_SETTINGS), activeRequests: 0, liveSessions: 0, accountRuntime: {},
  };
  const acpAccountModels = new Map<string, string>();
  let acpCancelled = false;
  let acpSequence = 0;
  const mockAcpModels = [{ id: 'gemini-4-argon-medium', name: 'Gemini 4 Argon (Medium)' }, { id: 'gemini-3.8-flash-low', name: 'Gemini 3.8 Flash (Low)' }];
  const validateAcpLabel = (value: unknown) => {
    const raw = readString(value); const label = raw.trim();
    if (!label || [...label].length > 80 || /[\u0000-\u001f\u007f-\u009f]/u.test(raw)) throw new Error('Enter an ACP account label of 1–80 characters without control characters');
    return label;
  };
  const ensureMockRuntime = (id: string): AcpAccountRuntime => (
    (acp.accountRuntime ??= {})[id] ??= { authState: 'unknown', modelCount: 0, activeRequests: 0, liveSessions: 0, operating: false, cooldowns: [] }
  );
  const markMockAccountReady = (id: string) => Object.assign(ensureMockRuntime(id), {
    authState: 'ready', modelCount: mockAcpModels.length, lastVerifiedAt: Math.floor(Date.now() / 1000), lastError: null, cooldowns: [],
  });
  const validateMockProxy = (value: unknown): string | null => {
    const raw = readString(value).trim();
    if (!raw) return null;
    const lower = raw.toLowerCase();
    const invalid = raw.length > 512 || /[\u0000-\u001f\u007f\s]/u.test(raw)
      || (lower !== 'direct' && !['http://', 'https://', 'socks5://', 'socks5h://', 'socks4://'].some((p) => lower.startsWith(p) && raw.length > p.length));
    if (invalid) throw new Error("Enter a valid proxy URL (http://, https://, socks5://, socks5h://) or 'direct'");
    return lower === 'direct' ? 'direct' : raw;
  };
  const clearMockAcp = () => Object.assign(acp, { authenticated: false, models: [], selectedModel: '', latestProbe: null });
  const activateAcpModels = (selected = acp.selectedModel || mockAcpModels[0].id, clearProbe = false) => {
    Object.assign(acp, { authenticated: true, error: null, models: clone(mockAcpModels), selectedModel: mockAcpModels.some((m) => m.id === selected) ? selected : mockAcpModels[0].id, ...(clearProbe ? { latestProbe: null } : {}) });
  };
  const runAcpOp = async <T,>(operation: string, action: () => T, pre?: () => void): Promise<T> => {
    if (acp.busy) throw new Error('An ACP operation is already running');
    acp.busy = true; acp.operation = operation; acp.error = null; acpCancelled = false; pre?.();
    try {
      await sleep(Math.max(delayMs, 250));
      if (acpCancelled) throw new Error('ACP request cancelled');
      return action();
    } catch (cause) { acp.error = cause instanceof Error ? cause.message : String(cause); throw cause; }
    finally { acp.busy = false; acp.operation = ''; }
  };
  const mockAcpOperation = (operation: string, action: () => void) => runAcpOp(operation, () => { action(); return clone(acp); });

  if (typeof window !== 'undefined') {
    const params = new URLSearchParams(window.location.search);
    if (params.get('mockAutoUpdate') === '0' || params.get('mockAutoUpdate') === 'false') {
      state.appUpdateInfo.autoUpdateSupported = false;
      state.appUpdateInfo.unsupportedReason = 'This application is not a portable version that supports automatic upgrades. Manually download the first supported version';
    }
  }

  let usageViewPreferences: Record<string, string> = {};
  let agentUsageCleared = false;
  let privacyMode: boolean | null = null;
  let themeSelection: ThemeSelection | null = null;
  if (scenario === 'empty') {
    state.usageEvents = []; state.usagePrices = []; state.usageBundledPrices = [];
    state.usageStorage.databaseSizeBytes = 0; state.usageStorage.totalRecords = 0;
    state.coreConfig.apiKeys = [];
  }
  const emit = (event: string, payload: unknown) => emitEvent(event, clone(payload));
  const emitConfigChanged = () => emit('config-files-changed', { paths: ['cpa-core/config.yaml'], errors: [] });
  if (scenario === 'running' && delayMs === 0 && typeof window !== 'undefined' && typeof window.setInterval === 'function') {
    let pulseSeq = 100;
    window.setInterval(() => {
      if ((typeof document !== 'undefined' && document.visibilityState === 'hidden') || !state.coreStatus.ready || state.usageEvents.length < 3) return;
      const slot = pulseSeq++ % 3;
      const latency = 460 + (pulseSeq % 5) * 65;
      state.usageEvents[slot] = {
        ...state.usageEvents[slot], id: `mock-live-${pulseSeq}`, row_id: `live-${pulseSeq}`, request_id: `mock-live-req-${pulseSeq}`,
        timestamp: new Date(Date.now() - latency).toISOString(), latency_ms: latency, failed: false, canceled: false, failure_status: 0, failure_body: '',
      };
      emit('usage-records-updated', {});
    }, 4200);
  }

  let configVersion = 1;
  const configDocument: ConfigDocument = { yaml: initialMockConfigYaml, etag: `"${'1'.padStart(64, '0')}"`, remarks: [], remarksUnavailable: false, source: 'managementApi' };
  let reverseProxyConfig = { enabled: false, listenHost: '0.0.0.0', listenPort: 443, targetPort: state.coreConfig.port, certPath: '', keyPath: '' };
  let reverseProxyRunning = false;
  const reverseProxyState = () => ({
    running: reverseProxyRunning,
    listening: reverseProxyRunning ? `${reverseProxyConfig.listenHost}:${reverseProxyConfig.listenPort}` : null,
    target: reverseProxyRunning ? `127.0.0.1:${reverseProxyConfig.targetPort || state.coreConfig.port}` : null,
    requestsTotal: reverseProxyRunning ? 18 : 0, error: null,
    hardening: { loopbackBind: state.coreConfig.host === '127.0.0.1', trustedProxies: reverseProxyRunning, restartRequired: false },
    config: clone(reverseProxyConfig),
  });

  type MockMcpServer = { id: string; name: string; transport: string; command: string | null; args: string[]; env: Record<string, string>; url: string | null; headers: Record<string, string>; enabled: boolean; description: string | null };
  let mcpServers: MockMcpServer[] = scenario === 'empty' ? [] : [
    { id: 'mcp-filesystem', name: 'filesystem', transport: 'stdio', command: 'npx', args: ['-y', '@modelcontextprotocol/server-filesystem', './workspace'], env: {}, url: null, headers: {}, enabled: true, description: 'Browser Mock local workspace file access server' },
    { id: 'mcp-docs-http', name: 'docs-search', transport: 'http', command: null, args: [], env: {}, url: 'http://127.0.0.1:8788/mcp', headers: {}, enabled: false, description: 'Browser Mock HTTP documentation search endpoint' },
  ];
  const normalizeMcpServer = (raw: JsonObject, fallbackId: string, name: string): MockMcpServer => ({
    id: readString(raw.id).trim() || fallbackId, name,
    transport: readString(raw.type || raw.transport) || (raw.url ? 'http' : 'stdio'),
    command: raw.command == null || raw.command === '' ? null : readString(raw.command),
    args: asArray(raw.args).map(String), env: clone(asObject(raw.env)) as Record<string, string>,
    url: raw.url == null || raw.url === '' ? null : readString(raw.url),
    headers: clone(asObject(raw.headers)) as Record<string, string>,
    enabled: raw.enabled !== false, description: raw.description == null ? null : readString(raw.description),
  });
  const mockSkills = scenario === 'empty' ? [] : [{
    id: 'skill-code-review', name: 'code-review', description: 'Structured pull request and diff review checklist for coding agents.',
    path: 'C:\\Users\\Mock\\.agents\\skills\\code-review\\SKILL.md', root: 'C:\\Users\\Mock\\.agents\\skills', source: 'project', enabled: true, fileCount: 2,
    body: '---\nname: code-review\ndescription: Structured pull request and diff review checklist for coding agents.\n---\n\n# Code Review Skill\n\n- Check correctness, edge cases, and security boundaries.\n- Verify tests cover new behavior.\n',
  }];

  const pluginMock = createPluginMock(state, pluginPages, onPluginWebview);
  const accountSwitchMock = createAccountSwitchMock();
  const rankingMock = createRankingMock(scenario);

  const setCoreProcess = (patch: Partial<typeof state.coreStatus>, runOnStartup?: boolean) => {
    Object.assign(state.coreStatus, patch);
    if (runOnStartup !== undefined) state.guiSettings.runOnStartup = runOnStartup;
    emit('core-status-changed', state.coreStatus);
    return clone(state.coreStatus);
  };
  const setManagementSecret = (nextSecret: string) => {
    state.managementSecretKey = nextSecret;
    Object.assign(state.coreConfig, {
      managementSecretConfigured: Boolean(nextSecret), managementSecretIsLegacyDefault: nextSecret === '123456',
      managementSecretReadable: Boolean(nextSecret),
      managementSecretMasked: nextSecret ? (nextSecret.length < 4 ? '••••••••' : `${nextSecret.slice(0, 2)}••••••${nextSecret.slice(-2)}`) : null,
    });
    return clone(state.coreConfig);
  };
  const buildPromptEditor = (client: string, req?: JsonObject) => {
    const builtinDefaultPrompt = `You are ${client}, a coding assistant.`;
    const supportsSwitch = client === 'claude-code' || client === 'claude-desktop';
    const defaultCustomized = Boolean(req?.defaultCustomized);
    const defaultPrompt = defaultCustomized ? readString(req?.defaultPrompt) : builtinDefaultPrompt;
    const models = req
      ? asArray(req.models).map(asObject).map((m) => ({ id: readString(m.id), customized: Boolean(m.customized), prompt: Boolean(m.customized) ? readString(m.prompt) : defaultPrompt, defaultPrompt, mode: readString(m.mode) || 'replace', preserveDynamicContext: m.preserveDynamicContext !== false }))
      : ['gpt-5.2-codex', 'claude-sonnet-4-6'].map((id) => ({ id, customized: false, prompt: defaultPrompt, defaultPrompt, mode: 'replace', preserveDynamicContext: true }));
    const overridesEnabled = typeof req?.overridesEnabled === 'boolean' ? req.overridesEnabled : claudePromptEditors.get(client)?.overridesEnabled ?? null;
    const anyActive = Boolean(req) && (!supportsSwitch || overridesEnabled !== false) && (defaultCustomized || models.some((m) => m.customized));
    return {
      client, defaultPrompt, builtinDefaultPrompt, defaultSource: 'template', defaultCustomized,
      ...(supportsSwitch && { overridesEnabled }),
      defaultMode: readString(req?.defaultMode) || 'replace', defaultPreserveDynamicContext: req?.defaultPreserveDynamicContext !== false,
      proxyActive: anyActive, proxyPort: anyActive ? 18331 : null, models,
    };
  };
  const buildBridgeStatus = (command: string, payload: JsonObject) => {
    const port = state.guiSettings.port || 8317;
    const apiKeys = state.coreConfig.apiKeys.length ? state.coreConfig.apiKeys : [{ apiKey: '123456', remark: 'Default' }];
    const built = command === 'antigravity_bridge_build_copy' || command === 'antigravity_bridge_launch_copy';
    const exe = `${BRIDGE_ROOT}\\dist\\Antigravity CPA\\Antigravity CPA.exe`;
    const snapshot = {
      platformSupported: true, runningUnderRosetta: false, supportedVersions: ['2.35.1', '2.35.2', '2.36.0'],
      bridgeRootDir: BRIDGE_ROOT, bridgeConfigPath: `${BRIDGE_ROOT}\\bridge-config.json`,
      diagnosticsDir: `${BRIDGE_ROOT}\\diagnostics`, profileDir: `${BRIDGE_ROOT}\\profile`,
      shareGeminiConfig: true, syncConversationHistory: Boolean((payload.settings as { syncConversationHistory?: boolean } | undefined)?.syncConversationHistory),
      originalRunning: false, localHistory: { copyConversationCount: 0, mergeableCount: 0, alreadyInOriginalCount: 0, fromBackup: false },
      source: { path: 'C:\\Mock\\Programs\\antigravity', exists: true, version: '2.36.0', minimumVersion: '2.35.1', supportedVersion: true, canBuild: true, hashVerified: true, message: null },
      electron: { expectedVersion: '44.9.1', archiveName: 'electron-v44.9.1-win32-x64.zip', archivePath: 'C:\\Mock\\cache\\electron-v44.9.1-win32-x64.zip', checksumsPath: 'C:\\Mock\\cache\\electron-44.9.1-SHASUMS256.txt', archiveExists: true, localOverride: false, archiveNameMismatch: false, checksumsExists: true, verified: true, sizeBytes: 118489088, error: null },
      copy: {
        outputDir: `${BRIDGE_ROOT}\\dist\\Antigravity CPA`, built, archMismatch: false, executablePath: exe, running: command === 'antigravity_bridge_launch_copy',
        metadata: built ? { version: '2.36.0', sourcePath: 'C:\\Mock\\Programs\\antigravity', builtAt: new Date().toISOString(), executablePath: exe, bridgeConfigPath: `${BRIDGE_ROOT}\\bridge-config.json`, loginIsolated: true, contextCapLifted: true, rendererPatched: true } : null,
      },
      cpa: { baseUrl: `http://127.0.0.1:${port}/v1`, port, selectedApiKey: apiKeys[0]?.apiKey || '123456', availableKeys: apiKeys.map((k) => ({ key: k.apiKey, masked: `${k.apiKey.slice(0, 3)}***`, remark: k.remark || 'Default' })) },
      connections: [{ id: 'mock-agy-cpa-1', source: 'cpa', model: 'claude-opus-4-6', displayName: null, baseUrl: `http://127.0.0.1:${port}/v1`, hasApiKey: true, wireMode: 'auto', contextTokens: 512000, reasoningEfforts: ['low', 'medium', 'high', 'xhigh', 'max'], defaultReasoningEfforts: [], supportsImages: true, enabled: true }],
      diagnostics: bridgeDiagnostics([{ id: 'ecpa-ext-mockagycpa1', groupId: 'ecpa-ext-mockagycpa1', connectionId: 'mock-agy-cpa-1', displayName: 'claude-opus-4-6 · CPA', placeholderModel: 'MODEL_PLACEHOLDER_M1200', model: 'claude-opus-4-6', source: 'cpa', effort: null, contextTokens: 512000, maxTokens: 552000, maxOutputTokens: 32768, supportsImages: true, supportsThinking: false }]),
    };
    return command === 'antigravity_bridge_merge_history_to_original' ? { mergedConversations: 0, skippedExisting: 0, copiedFiles: 0, status: snapshot } : snapshot;
  };

  const requireAcpAccount = (id: unknown) => {
    const acc = acp.accounts.find((a) => a.id === id);
    if (!acc) throw new Error('Unknown ACP account');
    return acc;
  };
  const decodeJsonObject = (data: unknown, err: string) => {
    const parsed: unknown = JSON.parse(new TextDecoder().decode(Uint8Array.from(asArray(data) as number[])));
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error(err);
    return asObject(parsed);
  };
  const upsertAuthFile = (name: string, build: (existing: JsonObject | undefined) => JsonObject) => {
    const existing = findAuthFile(state, name);
    const file = build(existing);
    if (existing) state.authFiles[state.authFiles.indexOf(existing)] = file; else state.authFiles.push(file);
  };
  const filteredUsage = (payload: JsonObject) => filterMockUsage(state.usageEvents, asObject(payload.query) as UsageQuery);
  const makeAliasBase = (req: JsonObject, modelIndex: number, source?: typeof state.aliasSources[number]) => ({
    position: { section: 'oauth-model-alias', providerIndex: null, modelIndex },
    sourceModel: source?.model ?? readString(req.sourceModel ?? req.model), alias: readString(req.alias),
    provider: source?.provider ?? (readString(req.provider) || 'Browser Mock'),
    kind: source?.kind ?? (readString(req.kind) || 'codex-oauth'), oauthChannel: readString(req.oauthChannel) || null,
  });

  const invoke = async (command: string, rawPayload?: unknown): Promise<unknown> => {
    await sleep(delayMs);
    const payload = asObject(rawPayload);
    if (scenario === 'error' && ERROR_SCENARIO_COMMANDS.has(command)) throw new Error(`Browser Mock error scenario: ${command}`);

    const pluginResponse = pluginMock.handle(command, payload);
    if (pluginResponse.handled) return pluginResponse.value;
    const accountSwitchResponse = accountSwitchMock.handle(command, payload);
    if (accountSwitchResponse !== undefined) return accountSwitchResponse;
    const rankingResponse = rankingMock.handle(command, payload);
    if (rankingResponse !== undefined) return rankingResponse;

    switch (command) {
      case 'plugin:app|version': return '0.2.97-mock';
      case 'plugin:app|name': return 'EasyCLIProxyAPI Browser Mock';
      case 'plugin:app|tauri_version': return '2.x-mock';
      case 'plugin:app|identifier': return 'com.cpa.gui.browser-mock';
      case 'plugin:dialog|open': {
        const opts = asObject(payload.options);
        if (opts.directory) return 'C:\\Users\\Mock\\Projects\\demo';
        const isZip = asArray(opts.filters).some((f) => asArray(asObject(f).extensions).includes('zip'));
        return isZip ? 'C:\\Users\\Mock\\Downloads\\mock-theme.zip' : 'C:\\Users\\Mock\\Certificates\\mock.pem';
      }
      case 'plugin:dialog|save': return 'C:\\Users\\Mock\\Downloads\\mock-output.json';
      case 'detect_core_platform': return { os: 'windows', arch: 'x86_64', assetOs: 'windows', assetArch: 'amd64', archiveKind: 'zip' };
      case 'get_linux_system_theme': return 'light';
      case 'detect_window_material': return null;
      case 'import_custom_theme': {
        if (!String(payload.path ?? '').trim()) throw new Error('not-found');
        return payload.overwrite ? { importedIds: ['harbor-dark'], existingIds: [] } : { importedIds: [], existingIds: ['harbor-dark'] };
      }
      case 'list_custom_themes': return {
        files: [
          { folder: 'harbor-dark', content: JSON.stringify(MOCK_CUSTOM_THEME) },
          { folder: 'harbor-image-dark', content: JSON.stringify({ ...MOCK_CUSTOM_THEME, id: 'harbor-image-dark', name: { en: 'Harbor Image', 'zh-CN': '港湾·图片', 'zh-TW': '港灣·圖片', ja: 'ハーバー・画像' }, assets: { backdropImage: 'assets/harbor.png' } }), backdropImage: 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=' },
        ],
        omitted: 0,
      };
      case 'set_app_locale': case 'open_external_url': case 'open_oauth_url': case 'resolve_windows_close_request':
      case 'open_auth_files_directory': case 'open_core_config_directory': case 'open_core_logs_directory': case 'open_custom_themes_directory':
      case 'set_window_material': case 'restart_agent_app': case 'restart_codex_app': case 'restart_opencode_app':
      case 'restart_codex_cli_daemon': case 'check_codex_oauth_login': case 'restore_codex_official_config':
      case 'create_agent_config_backup': case 'restore_agent_config_backup': case 'save_usage_events_export':
      case 'cancel_core_install': case 'save_api_access_remark': case 'submit_oauth_callback':
      case 'delete_agent_config_backup': case 'open_mcp_skills_directory': case 'antigravity_bridge_open_directory':
      case 'submit_acp_account_authorization': case 'remote_core_settings':
        return null;
      case 'launch_agent': {
        const args = parseAgentLaunchArguments(String(payload.customArguments ?? ''));
        if (!args) throw new Error('Invalid startup arguments');
        if (payload.target === 'app' && args.length) throw new Error('Custom arguments require a CLI target');
        if (payload.client === 'deepseek-harness' && hasDeepSeekArgumentConflict(args)) throw new Error('Use structured DeepSeek controls for these options');
        return null;
      }

      case 'get_cpa_connection': return { remoteActive: false, remoteSelected: false, endpoint: null, needsRepair: false, revision: 0 };
      case 'read_cpa_config_document':
      case 'save_cpa_config_document': {
        if (payload.revision !== 0) throw 'targetChanged';
        const fallbackEtag = (v: number) => `"local-yaml-sha256:${v.toString(16).padStart(64, '0')}"`;
        const fallbackDoc = (): ConfigDocument => ({ ...clone(configDocument), etag: fallbackEtag(configVersion), source: 'localYamlFallback', localFilePath: '/mock/cpa/config.yaml' });
        if (command === 'read_cpa_config_document') {
          if (scenario === 'error') return fallbackDoc();
          if (!state.coreStatus.ready) throw 'startCore';
          return clone(configDocument);
        }
        const isFallback = typeof payload.etag === 'string' && payload.etag.startsWith('"local-yaml-sha256:');
        if (!isFallback && scenario === 'error') throw 'unavailable';
        if (!state.coreStatus.ready && !(isFallback && scenario === 'error')) throw 'startCore';
        if (payload.etag !== (isFallback ? fallbackEtag(configVersion) : configDocument.etag)) throw 'conflict';
        if (typeof payload.yaml !== 'string') throw 'rejected';
        if (payload.yaml !== configDocument.yaml) {
          configDocument.yaml = payload.yaml;
          configDocument.etag = `"${(++configVersion).toString(16).padStart(64, '0')}"`;
        }
        for (const { key, remark } of (payload.remarks ?? []) as KeyRemark[]) {
          configDocument.remarks = configDocument.remarks.filter((e) => e.key !== key);
          if (remark) configDocument.remarks.push({ key, remark });
        }
        return { document: isFallback && scenario === 'error' ? fallbackDoc() : clone(configDocument), restartRequired: false, syncFailed: false, remarksFailed: false, readbackChanged: false };
      }
      case 'test_remote_cpa': case 'select_cpa_connection': case 'get_remote_cpa_keys': case 'save_remote_cpa_keys': throw 'notActive';

      case 'get_core_status': return clone(state.coreStatus);
      case 'main_window_active': return !document.hidden;
      case 'start_core_process':
        if (!state.coreStatus.installed) throw new Error('Browser Mock: install the core first');
        return setCoreProcess({ running: true, ready: true, managed: true, starting: false, processId: 42817, message: 'Browser Mock core is running' }, true);
      case 'stop_core_process':
        return setCoreProcess({ running: false, ready: false, managed: false, starting: false, processId: null, message: 'Browser Mock core is stopped' }, false);
      case 'restart_core_process':
        if (!state.coreStatus.installed) throw new Error('Browser Mock: install the core first');
        return setCoreProcess({ running: true, ready: true, managed: true, starting: false, processId: 42818, message: 'Browser Mock core restarted' });

      case 'get_usage_view_preferences': return clone(usageViewPreferences);
      case 'get_agent_usage': {
        const q = asObject(payload.query);
        return mockAgentUsageReport(typeof q.range === 'string' ? q.range : '7d', asArray(q.sources).filter((e): e is string => typeof e === 'string'), q.groupBy === 'model' ? 'model' : 'source', readString(q.granularity), agentUsageCleared || !state.coreStatus.installed || scenario === 'empty', readString(q.start), readString(q.end));
      }
      case 'sync_agent_usage':
        if (scenario === 'error') throw new Error('Browser Mock: Agent usage sync failed');
        return { skipped: false, changedFiles: 3, scannedFiles: 835, durationMs: 118, lastSyncAt: new Date().toISOString() };
      case 'get_agent_usage_storage': return { databaseSizeBytes: agentUsageCleared ? 0 : 4_718_592, dailyRows: agentUsageCleared ? 0 : 1_540, hourlyRows: agentUsageCleared ? 0 : 8_640, fileRows: agentUsageCleared ? 0 : 835, lastSyncAt: agentUsageCleared ? '' : new Date().toISOString() };
      case 'clear_agent_usage_history': agentUsageCleared = true; return null;
      case 'save_usage_view_preferences': {
        const v = asObject(payload.values);
        if (!payload.values || typeof payload.values !== 'object' || Array.isArray(payload.values) || Object.keys(v).length > 100 || Object.entries(v).some(([k, val]) => typeof val !== 'string' || new TextEncoder().encode(k).length > 128 || new TextEncoder().encode(val).length > 16_384 || (!k.startsWith('cpa-gui.usage-') && k !== 'cpa-gui.pricing-sync-source.v1'))) throw new Error('Invalid usage preferences');
        usageViewPreferences = clone(v) as Record<string, string>; return null;
      }
      case 'get_privacy_mode': return privacyMode;
      case 'save_privacy_mode': if (typeof payload.enabled !== 'boolean') throw new Error('Invalid privacy mode'); privacyMode = payload.enabled; return null;
      case 'get_theme_selection': return clone(themeSelection);
      case 'save_theme_selection': if (!isThemeSelection(payload.selection) || Object.keys(payload.selection).some((k) => !['version', 'selectedId', 'lastLightId', 'lastDarkId'].includes(k))) throw new Error('Invalid theme selection'); themeSelection = clone(payload.selection); return null;

      case 'get_gui_settings': return clone(state.guiSettings);
      case 'get_core_config_settings': return clone(state.coreConfig);
      case 'get_extended_core_config': return clone(state.extendedConfig);
      case 'save_extended_core_config': {
        const changes = asArray(payload.changes) as TemplateConfigChange[];
        for (const c of changes) {
          const orig = readTemplatePath(state.extendedConfig, c.path);
          if (orig.exists !== c.expectedExists || (orig.exists && !sameTemplateValue(orig.value, c.expected))) {
            throw new Error(`Configuration changed externally: ${c.path.join('.')}. Discard this group's changes and edit the latest values.`);
          }
        }
        const before = state.extendedConfig;
        state.extendedConfig = applyTemplateChanges(before, changes);
        const syncValues: JsonObject = {};
        for (const [key, path] of Object.entries(CORE_CONFIG_PATHS)) {
          if (!changes.some((c) => c.path.join('.') === path)) continue;
          const cur = readTemplatePath(state.extendedConfig, path.split('.'));
          if (cur.exists) syncValues[key] = cur.value;
          else if (key === 'requestLog' || key === 'pluginsEnabled') syncValues[key] = false;
        }
        Object.assign(state.coreConfig, syncValues);
        const restartPrefixes = ['server.host', 'server.port', 'server.tls', 'server.trusted-proxies', 'server.discovery', 'management', 'oauth.auth-dir'];
        const restartRequired = changes.some((c) => !sameTemplateValue(readTemplatePath(before, c.path), readTemplatePath(state.extendedConfig, c.path)) && restartPrefixes.some((p) => c.path.join('.') === p || c.path.join('.').startsWith(`${p}.`)));
        emitConfigChanged();
        return { config: clone(state.extendedConfig), restartRequired };
      }
      case 'get_software_settings': return clone(state.softwareSettings);
      case 'get_core_tls_settings': return clone(state.tlsSettings);
      case 'get_core_sensitive_words_settings': return clone(state.sensitiveWords);
      case 'fetch_latest_sensitive_word_rules': return { rules: [{ provider: 'antigravity', kind: 'replace', target: 'Codex', replacement: 'Cloud Assistant' }, { provider: 'devin', kind: 'replace', target: 'Claude Code', replacement: 'Devin Assistant' }, { provider: 'antigravity', kind: 'obfuscate', target: 'cloud-word', replacement: '' }] };
      case 'save_core_sensitive_words_settings': state.sensitiveWords = clone(asObject(payload.settings)) as typeof state.sensitiveWords; emitConfigChanged(); return clone(state.sensitiveWords);
      case 'save_software_settings': Object.assign(state.softwareSettings, asObject(payload.settings)); return clone(state.softwareSettings);
      case 'save_core_tls_settings':
        Object.assign(state.tlsSettings, asObject(payload.settings));
        state.extendedConfig = applyTemplateChanges(state.extendedConfig, [{ path: ['server', 'tls'], value: { enable: state.tlsSettings.enabled, cert: state.tlsSettings.cert, key: state.tlsSettings.key }, remove: false, expected: null, expectedExists: false }]);
        emitConfigChanged(); return clone(state.tlsSettings);
      case 'save_core_logging_settings': case 'save_network_endpoint_settings':
      case 'save_retry_settings': case 'save_session_routing_settings': { const config = updateCoreConfig(state, payload); emitConfigChanged(); return config; }
      case 'set_core_routing_strategy': { const config = updateCoreConfig(state, { settings: { routingStrategy: readString(payload.strategy) } }); emitConfigChanged(); return config; }
      case 'set_core_proxy_url': {
        const proxyUrl = readString(payload.proxyUrl).trim();
        const proxyOverride = typeof payload.proxyOverride === 'boolean' ? payload.proxyOverride : Boolean(proxyUrl);
        const config = updateCoreConfig(state, { settings: { proxyUrl: proxyOverride ? proxyUrl : '', proxyOverride } }); emitConfigChanged(); return config;
      }
      case 'set_core_session_affinity': return updateCoreConfig(state, { settings: { routingSessionAffinity: Boolean(payload.enabled) } });
      case 'set_core_session_affinity_ttl': return updateCoreConfig(state, { settings: { routingSessionAffinityTtl: readString(payload.ttl) } });
      case 'add_core_api_key': state.coreConfig.apiKeys.push({ apiKey: readString(payload.apiKey), remark: readString(payload.remark) }); return clone(state.coreConfig);
      case 'update_core_api_key': { const e = state.coreConfig.apiKeys.find((i) => i.apiKey === payload.originalApiKey); if (e) Object.assign(e, { apiKey: readString(payload.apiKey), remark: readString(payload.remark) }); return clone(state.coreConfig); }
      case 'delete_core_api_key': state.coreConfig.apiKeys = state.coreConfig.apiKeys.filter((i) => i.apiKey !== payload.apiKey); return clone(state.coreConfig);
      case 'get_core_management_secret_key': return state.coreConfig.managementSecretConfigured ? state.managementSecretKey : null;
      case 'set_core_management_secret_key': return setManagementSecret(readString(payload.secretKey).trim());
      case 'clear_core_management_secret_key': return setManagementSecret('');

      case 'get_auto_update_status': return clone(state.autoUpdate);
      case 'set_auto_update_settings': {
        const settings = asObject(payload.settings) as AutoUpdateSettings;
        const invalid = validateAutoUpdateSettings(settings);
        if (invalid) throw new Error(invalid);
        if (state.autoUpdate.phase === 'installing') throw new Error('An update is being installed');
        state.autoUpdate.settings = clone(settings); state.autoUpdate.phase = settings.enabled ? 'waiting-update' : 'disabled'; return clone(state.autoUpdate);
      }
      case 'retry_auto_update':
        if (state.autoUpdate.phase === 'installing') throw new Error('An update is being installed');
        state.autoUpdate.error = null; state.autoUpdate.phase = 'waiting-update'; return clone(state.autoUpdate);
      case 'check_app_update': return clone({ ...state.appUpdateInfo, skippedReleaseNotes: state.appUpdateInfo.updateAvailable ? state.appUpdateInfo.skippedReleaseNotes : [] });
      case 'refresh_managed_codex_model_catalog': return false;
      case 'get_app_update_task': return clone(state.appUpdateTask);
      case 'start_app_update':
        if (payload.preserveCore && !state.appUpdateInfo.preserveCoreSupported) throw new Error('Preserving the core is unsupported');
        Object.assign(state.appUpdateTask, { running: true, cancellable: true, phase: 'downloading', preserveCore: payload.preserveCore === true, targetVersion: typeof payload.expectedVersion === 'string' ? payload.expectedVersion : state.appUpdateInfo.latestVersion, downloadedBytes: 18 * 1024 * 1024, totalBytes: state.appUpdateInfo.downloadSizeBytes, percent: 38, message: 'Browser Mock is downloading an update' });
        emit('app-update-progress', state.appUpdateTask); return clone(state.appUpdateTask);
      case 'cancel_app_update': Object.assign(state.appUpdateTask, { running: false, cancellable: false, phase: 'cancelled', message: 'Browser Mock update canceled' }); emit('app-update-progress', state.appUpdateTask); return null;
      case 'check_latest_core': return clone(state.coreLatest);
      case 'list_core_versions': return clone(state.coreVersions);
      case 'get_core_install_task': return clone(state.coreInstallTask);
      case 'install_core_version':
      case 'install_bundled_core': {
        const source = command === 'install_bundled_core' ? BUNDLED_CORE : state.coreLatest;
        const result = { version: command === 'install_bundled_core' ? source.version : readString(payload.version) || source.version, assetName: source.assetName, installDir: state.coreStatus.installDir, binaryPath: 'C:\\EasyCLIProxyAPI\\cpa-core\\cli-proxy-api.exe' };
        Object.assign(state.coreStatus, { installed: true, currentVersion: result.version, binaryPath: result.binaryPath, message: 'Browser Mock core installed' });
        Object.assign(state.coreInstallTask, { running: false, cancellable: false, phase: 'completed', downloaded: 64 * 1024 * 1024, total: 64 * 1024 * 1024, percent: 100, message: 'Browser Mock installation complete', result });
        emit('core-install-progress', state.coreInstallTask); emit('core-status-changed', state.coreStatus); return clone(result);
      }
      case 'detect_bundled_core': return clone(BUNDLED_CORE);
      case 'get_version_source_settings': case 'set_prefer_gitcode_downloads': return clone(state.versionSource);
      case 'set_download_source': state.versionSource.source = readString(payload.source) || 'github'; return clone(state.versionSource);
      case 'add_custom_download_mirror': { const u = readString(payload.url); if (u && !state.versionSource.customMirrors.includes(u)) state.versionSource.customMirrors.push(u); return clone(state.versionSource); }
      case 'remove_custom_download_mirror':
        state.versionSource.customMirrors = state.versionSource.customMirrors.filter((u) => u !== payload.url);
        if (state.versionSource.source === `custom:${payload.url}`) state.versionSource.source = 'github'; return clone(state.versionSource);

      case 'management_request': return clone(managementResponse(state, payload));
      case 'import_vertex_credential': {
        const sa = decodeJsonObject(payload.data, 'invalid json');
        const projectId = readString(sa.project_id).trim(); const email = readString(sa.client_email).trim();
        if (!projectId || !readString(sa.private_key).trim()) throw new Error('invalid service account');
        const location = readString(payload.location).trim() || 'us-central1';
        const name = `vertex-${projectId.replace(/[\\/:]/g, '_').replace(/ /g, '-')}.json`;
        upsertAuthFile(name, (e) => ({ name, provider: 'vertex', type: 'vertex', project_id: projectId, email, location, service_account: clone(sa), source: 'file', auth_index: e?.auth_index ?? `mock-vertex-${crypto.randomUUID()}`, modtime: Date.now() }));
        return { status: 'ok', project_id: projectId, email, location, 'auth-file': name };
      }
      case 'upload_auth_file': {
        const name = readString(payload.name) || 'uploaded-mock.json';
        const content = decodeJsonObject(payload.data, 'Browser Mock: credential must be a JSON object');
        upsertAuthFile(name, (e) => ({ ...clone(content), name, provider: readString(content.provider || content.type) || 'codex', source: 'file', auth_index: e?.auth_index ?? `mock-upload-${crypto.randomUUID()}`, modtime: Date.now() }));
        return { ok: true, name };
      }
      case 'resolve_api_access_remarks': return asArray(payload.queries).map((q) => readString(asObject(q).providerName) || 'Browser Mock Provider');
      case 'cancel_health_probes': return null;
      case 'provider_health_probe': return { firstTokenLatencyMs: 184, responseLatencyMs: 642 };
      case 'core_health_probe':
        if (!state.coreStatus.ready) throw new Error('Browser Mock: the core is not ready');
        if (!readString(payload.model).trim()) throw new Error('Select a model first');
        return { firstTokenLatencyMs: 184, responseLatencyMs: 642 };

      case 'get_acp_status': return clone(acp);
      case 'set_acp_upstream_enabled':
        if (acp.busy) throw new Error('An ACP operation is already running');
        if (payload.enabled && !acp.authenticated) throw new Error('Connect ACP first');
        acp.upstreamEnabled = payload.enabled === true; acp.upstreamUrl = acp.upstreamEnabled ? 'http://127.0.0.1:18319/v1' : null; acp.latestProbe = null; return clone(acp);
      case 'add_acp_account': {
        const label = validateAcpLabel(payload.label);
        if (!acp.executable) throw new Error('Install official Antigravity CLI before adding an account');
        if (acp.accounts.filter((a) => a.saved).length >= 64) throw new Error('Up to 64 ACP accounts can be saved');
        return mockAcpOperation('login', () => {
          const id = (++acpSequence).toString(16).padStart(32, '0');
          acpAccountModels.set(acp.activeAccount, acp.selectedModel);
          acp.accounts = [...acp.accounts.filter((a) => a.id !== 'default' || a.saved), { id, label, email: 'work.acp@example.test', saved: true }];
          acp.activeAccount = id; markMockAccountReady(id); activateAcpModels(mockAcpModels[0].id, true);
        });
      }
      case 'rename_acp_account': { const label = validateAcpLabel(payload.label); return mockAcpOperation('rename', () => { requireAcpAccount(payload.accountId).label = label; }); }
      case 'update_acp_account_settings': {
        const acc = requireAcpAccount(readString(payload.accountId)); const p = asObject(payload.patch);
        if (p.label !== undefined) acc.label = validateAcpLabel(p.label);
        if (p.enabled !== undefined) acc.enabled = Boolean(p.enabled);
        if (p.priority !== undefined) acc.priority = Math.max(0, Math.floor(readNumber(p.priority, 0)));
        if (p.weight !== undefined) { const w = Math.floor(readNumber(p.weight, 1)); if (w < 1 || w > 100) throw new Error('ACP account weight must be between 1 and 100'); acc.weight = w; }
        if (p.maxConcurrency !== undefined) { const c = Math.floor(readNumber(p.maxConcurrency, 1)); if (c < 1 || c > 16) throw new Error('ACP account max concurrency must be between 1 and 16'); acc.maxConcurrency = c; }
        if (p.proxyUrl !== undefined) acc.proxyUrl = validateMockProxy(p.proxyUrl);
        return clone(acp);
      }
      case 'update_acp_pool_settings': {
        const merged: AcpPoolSettings = { ...(acp.poolSettings || DEFAULT_ACP_POOL_SETTINGS), ...(asObject(payload.settings) as Partial<AcpPoolSettings>) };
        for (const [k, min, max, msg] of ACP_POOL_LIMITS) if (Number(merged[k]) < min || Number(merged[k]) > max) throw new Error(msg);
        if (merged.cooldownMaxSecs < merged.cooldownBaseSecs || merged.cooldownMaxSecs > 86400) throw new Error('ACP cooldown max must be between 10 and 86400 seconds');
        acp.poolSettings = merged; return clone(acp);
      }
      case 'verify_acp_account': {
        const id = readString(payload.accountId); const acc = requireAcpAccount(id);
        if (!acp.executable) throw new Error('Install official Antigravity CLI before connecting');
        return mockAcpOperation('refresh', () => { acc.saved = true; markMockAccountReady(id); if (acp.activeAccount === id) activateAcpModels(); });
      }
      case 'verify_all_acp_accounts':
        if (!acp.executable) throw new Error('Install official Antigravity CLI before connecting');
        return mockAcpOperation('verify_all', () => {
          for (const acc of acp.accounts) if (acc.enabled !== false && (acc.saved || acc.id === acp.activeAccount)) { markMockAccountReady(acc.id); if (acc.id === acp.activeAccount) activateAcpModels(); }
        });
      case 'reset_acp_account_cooldown': {
        const id = payload.accountId ? readString(payload.accountId) : null;
        for (const [k, rt] of Object.entries(acp.accountRuntime ??= {})) if (!id || k === id) { rt.cooldowns = []; rt.lastError = null; if (rt.authState === 'auth_required' || rt.authState === 'error') rt.authState = 'unknown'; }
        return clone(acp);
      }
      case 'remove_acp_account': return mockAcpOperation('remove', () => {
        const id = readString(payload.accountId); requireAcpAccount(id);
        acp.accounts = acp.accounts.filter((a) => a.id !== id); acpAccountModels.delete(id); delete acp.accountRuntime?.[id];
        if (!acp.accounts.length) acp.accounts = [{ id: 'default', label: 'Default', email: null, saved: false }];
        if (acp.activeAccount === id) { acp.activeAccount = acp.accounts[0].id; clearMockAcp(); }
      });
      case 'logout_acp_account': return mockAcpOperation('logout', () => {
        const id = payload.accountId ? readString(payload.accountId) : acp.activeAccount; const acc = requireAcpAccount(id);
        delete acp.accountRuntime?.[id]; if (id === acp.activeAccount) clearMockAcp(); acc.email = null;
      });
      case 'switch_acp_account': {
        const id = readString(payload.accountId); requireAcpAccount(id);
        return mockAcpOperation('refresh', () => { acpAccountModels.set(acp.activeAccount, acp.selectedModel); acp.activeAccount = id; markMockAccountReady(id); activateAcpModels(acpAccountModels.get(id) || mockAcpModels[0].id, true); });
      }
      case 'relogin_acp_account':
      case 'acp_connect': return mockAcpOperation('login', () => {
        const id = command === 'relogin_acp_account' && payload.accountId ? readString(payload.accountId) : acp.activeAccount;
        const acc = command === 'relogin_acp_account' ? requireAcpAccount(id) : acp.accounts.find((a) => a.id === id);
        if (acc) { acc.saved = true; acc.email = acc.id === 'default' ? 'personal.acp@example.test' : 'work.acp@example.test'; markMockAccountReady(acc.id); }
        if (id === acp.activeAccount) activateAcpModels(acp.selectedModel, true);
      });
      case 'select_acp_model':
        if (acp.busy) throw new Error('Wait for the current ACP operation to finish');
        if (!acp.models.some((m) => m.id === payload.model)) throw new Error('Refresh available ACP models first');
        acp.selectedModel = readString(payload.model); acp.latestProbe = null; return clone(acp);
      case 'test_acp_connection': {
        const accountId = payload.accountId ? readString(payload.accountId) : acp.activeAccount;
        const model = payload.model ? readString(payload.model) : acp.selectedModel;
        if (!acp.busy && (!acp.authenticated || !model)) throw new Error('Refresh available ACP models first');
        return runAcpOp('test', () => clone(acp.latestProbe = { text: 'ACP_OK', model, durationMs: 9214, firstTextMs: 8780, stopReason: 'end_turn', accountId }), () => { acp.latestProbe = null; });
      }
      case 'cancel_acp_operation': acpCancelled = true; return null;

      case 'list_oauth_browsers': return [{ id: 'default', label: 'System default browser' }, { id: 'chrome', label: 'Google Chrome (Mock)' }, { id: 'edge', label: 'Microsoft Edge (Mock)' }];
      case 'start_oauth_login': {
        const provider = readString(payload.provider) || 'codex'; const session = `mock-oauth-${provider}-${Date.now()}`;
        state.oauthSessions.set(session, provider);
        return { url: `https://example.com/mock-oauth/${provider}?state=${session}`, state: session, opened: readString(payload.browser) !== 'none', openError: null };
      }
      case 'get_oauth_status': {
        const provider = state.oauthSessions.get(readString(payload.state));
        if (!provider) return { status: 'error', error: 'Unknown or canceled mock OAuth session' };
        if (!state.authFiles.some((f) => f.name === `${provider}-mock-login.json`)) {
          const expired = state.authFiles.find((f) => f.provider === provider && f.status === 'error');
          state.authFiles.push({ name: `${provider}-mock-login.json`, provider, type: provider, source: 'file', auth_index: `mock-${provider}-${state.authFiles.length + 1}`, priority: 0, disabled: false, modtime: Date.now(), ...(expired ? { email: expired.email, account_id: expired.account_id, status: 'active' } : {}) });
        }
        return { status: 'ok', error: null };
      }

      case 'get_usage_collector_status': return { state: state.coreStatus.ready ? 'collecting' : 'waiting-core', message: state.coreStatus.ready ? 'Browser Mock is collecting usage records' : 'Waiting for the core to start', lastCollectedAt: new Date().toISOString(), totalRecords: state.usageEvents.length };
      case 'get_usage_overview': return mockUsageOverview(filteredUsage(payload), state.usagePrices, asObject(payload.query).speed_mode, state.usageBundledPrices);
      case 'get_usage_analysis': { const a = mockUsageAnalysis(filteredUsage(payload)); if (scenario === 'empty') delete a.upstreams; return a; }
      case 'get_usage_events': {
        const q = asObject(payload.query); const page = Math.max(1, readNumber(q.page, 1)); const pageSize = Math.max(1, readNumber(q.page_size, 50));
        const events = filteredUsage(payload); const start = (page - 1) * pageSize;
        return { items: clone(events.slice(start, start + pageSize)), total: events.length, page, pageSize, totalPages: Math.max(1, Math.ceil(events.length / pageSize)) };
      }
      case 'get_usage_pricing': return clone(mockUsagePricing(filteredUsage(payload), state.usagePrices, asObject(payload.query) as UsageQuery, state.usageBundledPrices));
      case 'get_usage_storage_settings': return clone(state.usageStorage);
      case 'save_usage_storage_settings': state.usageStorage.maxDatabaseSizeMb = readNumber(payload.maxDatabaseSizeMb); state.usageStorage.deletedRecords = 0; return clone(state.usageStorage);
      case 'shrink_usage_database':
        state.usageStorage.databaseSizeBytes = readNumber(payload.targetDatabaseSizeMb, 64) * 1024 * 1024;
        state.usageStorage.deletedRecords = 42; state.usageStorage.totalRecords = Math.max(0, state.usageStorage.totalRecords - 42); return clone(state.usageStorage);
      case 'repair_usage_cache_records': return { scanned: 312, repaired: 3, deleted: 1, backupPath: 'C:\\EasyCLIProxyAPI\\usage-records\\backups\\mock.sqlite' };
      case 'save_usage_model_price': {
        const n = asObject(payload.price ?? payload);
        const model = readString(n.model).trim();
        if (!model) throw new Error('Model name cannot be empty');
        const prompt = readNumber(n.prompt);
        const completion = readNumber(n.completion);
        const cacheRead = n.cacheRead == null ? 0 : readNumber(n.cacheRead);
        const cacheCreation = n.cacheCreation == null ? 0 : readNumber(n.cacheCreation);
        if ([prompt, completion, cacheRead, cacheCreation].some((v) => !Number.isFinite(v) || v < 0)) {
          throw new Error(`Model ${model} contains invalid pricing`);
        }
        const row: ModelPrice = {
          model, prompt, completion, cacheRead, cacheCreation,
          promptConfigured: typeof n.promptConfigured === 'boolean' ? n.promptConfigured : n.prompt != null,
          completionConfigured: typeof n.completionConfigured === 'boolean' ? n.completionConfigured : n.completion != null,
          cacheReadConfigured: typeof n.cacheReadConfigured === 'boolean' ? n.cacheReadConfigured : n.cacheRead != null,
          cacheCreationConfigured: typeof n.cacheCreationConfigured === 'boolean' ? n.cacheCreationConfigured : n.cacheCreation != null,
          source: 'manual', sourceModelId: '', updatedAtMs: Date.now(),
        };
        const lower = model.toLowerCase();
        state.usagePrices = state.usagePrices.filter((p) => p.model.toLowerCase() !== lower);
        state.usagePrices.push(row);
        return null;
      }
      case 'delete_usage_model_price': {
        const lower = readString(payload.model).trim().toLowerCase();
        const savedBefore = state.usagePrices.length;
        state.usagePrices = state.usagePrices.filter((p) => p.model.toLowerCase() !== lower);
        if (state.usagePrices.length === savedBefore) {
          state.usageBundledPrices = state.usageBundledPrices.filter((p) => p.model.toLowerCase() !== lower);
        }
        return null;
      }
      case 'delete_usage_manual_prices': {
        const models = asArray(payload.models);
        const manual = new Set(state.usagePrices.filter((p) => p.source === 'manual').map((p) => p.model));
        if (models.some((model) => typeof model !== 'string' || !manual.delete(model))) throw new Error('Model prices changed. Refresh the list and try again.');
        const toDelete = new Set(models as string[]);
        state.usagePrices = state.usagePrices.filter((p) => !(p.source === 'manual' && toDelete.has(p.model)));
        return null;
      }
      case 'preview_usage_model_prices': {
        const syncSource = readString(payload.source) === 'litellm' ? 'litellm-sync' : 'models.dev';
        const merged = new Map<string, ModelPrice>();
        for (const p of [...state.usageBundledPrices, ...state.usagePrices]) {
          merged.set(p.model.toLowerCase(), { ...clone(p), source: syncSource, sourceModelId: p.sourceModelId || p.model });
        }
        return { source: readString(payload.source) || 'models-dev', sourceUrl: 'https://example.com/browser-mock-prices.json', matches: [...merged.values()], unmatched: ['mock-unknown-model'] };
      }
      case 'apply_usage_model_prices': {
        const prices = asArray(payload.prices);
        for (const price of prices) {
          const item = asObject(price);
          await invoke('save_usage_model_price', { price: item });
          const lower = readString(item.model).trim().toLowerCase();
          const saved = state.usagePrices.find((p) => p.model.toLowerCase() === lower);
          if (saved) {
            saved.source = readString(item.source) === 'litellm-sync' ? 'litellm-sync' : 'models.dev';
            saved.sourceModelId = readString(item.sourceModelId).trim() || saved.model;
          }
        }
        return { imported: prices.length };
      }

      case 'get_agent_environment_options': return { supported: false, defaultDirectory: '/home/user/.config', distributions: [] };
      case 'get_agent_config_statuses': case 'refresh_agent_config_statuses': return clone(state.agentStatuses);
      case 'get_core_models': if (!state.coreStatus.ready) throw new Error('Browser Mock: the core is not ready'); return clone(AGENT_MODELS);
      case 'get_agent_models': return clone(AGENT_MODELS);
      case 'update_agent_config': case 'apply_agent_config_template': case 'install_pi_provider':
      case 'update_pi_provider': case 'repair_pi_provider': case 'set_agent_config_enabled':
      case 'close_codex_config_modification': return createActionResult(payload);
      case 'uninstall_pi_provider': return { ...createActionResult(payload), enabled: false, model: null };
      case 'check_pi_provider_update': return { installedVersion: '0.4.2', latestVersion: '0.4.3', updateAvailable: true };
      case 'clear_codex_config': return ['C:\\Users\\Mock\\.codex\\config.toml'];
      case 'preview_agent_config_template': return { revision: 'mock-template-r1', files: ['settings.json', 'models.json'] };
      case 'get_deepseek_harness_process_status': return clone(state.deepSeekStatus);
      case 'stop_deepseek_harness_process': return clone(state.deepSeekStatus = { running: false, pid: null, mode: null });
      case 'restart_deepseek_harness_process': return clone(state.deepSeekStatus = { running: true, pid: 43110, mode: 'web' });
      case 'list_agent_config_backups': return { versions: [{ id: 'mock-backup-2026-09-25', createdAt: isoHoursAgo(5), fileCount: 2, location: 'C:\\EasyCLIProxyAPI\\agent-backups\\mock-backup-2026-09-25', files: [{ path: 'settings.json', exists: true, size: 1_428 }, { path: 'models.json', exists: true, size: 3_260 }], restorable: true, error: null }] };
      case 'preview_agent_config_backup': return { revision: 'mock-backup-r1', files: [{ path: 'settings.json', exists: true, size: 1_428 }], differences: [{ file: 'settings.json', field: 'model', before: 'gpt-5.1-codex', after: 'gpt-5.2-codex' }] };

      case 'get_thinking_aliases': return clone(state.thinkingAliases);
      case 'get_speed_aliases': return clone(state.speedAliases);
      case 'get_model_alias_sources': case 'get_thinking_alias_sources': case 'get_speed_alias_sources': return clone(state.aliasSources);
      case 'get_model_alias_edit_source': {
        const alias = readString(payload.alias); const entry = state.thinkingAliases.find((i) => i.alias === alias);
        const source = state.aliasSources.find((i) => i.model === entry?.sourceModel) ?? state.aliasSources[0];
        return { source: clone(source), effort: entry?.effort ?? null, fast: state.speedAliases.some((i) => i.alias === alias && i.serviceTier === 'priority'), serviceTier: state.speedAliases.find((i) => i.alias === alias)?.serviceTier ?? null };
      }
      case 'create_thinking_alias': {
        const req = asObject(payload.request ?? payload);
        const entry = { ...makeAliasBase(req, state.thinkingAliases.length, state.aliasSources.find((i) => i.id === req.sourceId)), effort: readString(req.effort) || null };
        const orig = readString(req.originalAlias) || entry.alias;
        state.speedAliases = state.speedAliases.filter((i) => i.alias !== orig && i.alias !== entry.alias);
        const tier = readString(req.serviceTier) || (req.fast ? 'priority' : '');
        if (tier) state.speedAliases.push({ ...entry, serviceTier: tier });
        return clone(state.thinkingAliases = [...state.thinkingAliases.filter((i) => i.alias !== orig && i.alias !== entry.alias), entry]);
      }
      case 'delete_thinking_alias': return clone(state.thinkingAliases = state.thinkingAliases.filter((i) => i.alias !== payload.alias));
      case 'create_speed_alias': {
        const req = asObject(payload.request ?? payload);
        const entry = { ...makeAliasBase(req, state.speedAliases.length), serviceTier: readString(req.serviceTier) || 'priority' };
        return clone(state.speedAliases = [...state.speedAliases.filter((i) => i.alias !== entry.alias), entry]);
      }
      case 'delete_speed_alias': return clone(state.speedAliases = state.speedAliases.filter((i) => i.alias !== payload.alias));

      case 'get_agent_system_prompt_editor': { const c = readString(payload.client) || 'zcode'; return clone(claudePromptEditors.get(c) ?? buildPromptEditor(c)); }
      case 'save_agent_system_prompt_editor': {
        const req = asObject(payload.request); const c = readString(req.client) || 'zcode'; const ed = buildPromptEditor(c, req);
        if (c === 'claude-code' || c === 'claude-desktop') claudePromptEditors.set(c, ed); return clone(ed);
      }
      case 'get_codex_model_catalog_editor': return clone(state.codexCatalog);
      case 'get_codex_subagent_config': return clone(state.codexSubagents);
      case 'save_codex_subagent_config': state.codexSubagents = { ...state.codexSubagents, ...asObject(payload.config) } as typeof state.codexSubagents; return { outcome: 'updated', enabled: true, model: null, changedFiles: ['~/.codex/config.toml'], conflictFiles: [] };
      case 'save_codex_model_catalog_editor': {
        const req = asObject(payload.request);
        if (req.review_model !== undefined) state.codexCatalog.defaultAutoReviewModel = readString(asObject(req.review_model).model) || null;
        const models = asArray(req.models).map(asObject);
        const updated = state.codexCatalog.models.map((m) => { const u = models.find((i) => i.slug === m.slug); return u ? { ...m, configuration: clone(asObject(u.configuration)) as typeof m.configuration, customized: true } : m; });
        const order = models.map((i) => String(i.slug));
        state.codexCatalog.models = [...order.map((s) => updated.find((m) => m.slug === s)).filter((m): m is NonNullable<typeof m> => Boolean(m)), ...updated.filter((m) => !order.includes(m.slug))];
        state.codexCatalog.revision = `mock-catalog-${Date.now()}`; return { snapshot: clone(state.codexCatalog), synchronizationError: null };
      }
      case 'get_deepseek_harness_model_catalog_editor': return clone(state.harnessCatalog);
      case 'save_deepseek_harness_model_catalog_editor': return clone(state.harnessCatalog = { ...state.harnessCatalog, ...clone(asObject(payload.request)), revision: `mock-harness-${Date.now()}`, configured: true } as typeof state.harnessCatalog);

      case 'list_codex_sessions': {
        const req = asObject(payload.request); const offset = Math.max(0, readNumber(req.offset)); const limit = Math.max(1, readNumber(req.limit, 50));
        return { codexHome: 'C:\\Users\\Mock\\.codex', databasePaths: ['C:\\Users\\Mock\\.codex\\state.sqlite'], sessions: clone(state.codexSessions.slice(offset, offset + limit)), totalCount: state.codexSessions.length, offset, limit, hasMore: offset + limit < state.codexSessions.length, warnings: [] };
      }
      case 'get_codex_session_context': return clone(mockSessionContext(state, String(asObject(payload.request).sessionId || 'mock-session-id')));
      case 'open_codex_session_rollout': if (!mockSessionContext(state, String(asObject(payload.request).sessionId || '')).rolloutPath) throw new Error('This session has no rollout file to open'); return null;
      case 'save_codex_session_context': {
        const req = asObject(payload.request); const sessionId = String(req.sessionId || ''); const ctx = clone(mockSessionContext(state, sessionId));
        for (const k of ['title', 'cwd', 'model', 'modelProvider'] as const) if (typeof req[k] === 'string') ctx[k] = req[k] as string;
        if (typeof req.archived === 'boolean') ctx.archived = req.archived;
        ctx.updatedAtMs = Date.now();
        for (const entry of asArray(req.messageUpdates)) {
          const u = asObject(entry); const idx = ctx.messages.findIndex((m) => m.lineNumber === Number(u.lineNumber));
          if (idx < 0) continue;
          if (u.deleted) { ctx.messages.splice(idx, 1); continue; }
          if (typeof u.content === 'string') ctx.messages[idx].content = u.content;
          if (typeof u.role === 'string') ctx.messages[idx].role = u.role;
        }
        let nextLine = ctx.messages.reduce((max, m) => Math.max(max, m.lineNumber), 0) + 1;
        for (const entry of asArray(req.newMessages)) { const m = asObject(entry); ctx.messages.push({ id: `mock-message-${nextLine}`, lineNumber: nextLine++, role: String(m.role || 'user'), timestamp: new Date().toISOString(), content: String(m.content || ''), rawType: 'response_item', model: ctx.model, callId: null }); }
        ctx.messages.forEach((m, i) => { m.lineNumber = i + 2; m.id = `msg-${m.lineNumber}`; });
        ctx.rawJsonl = mockSessionRawJsonl(ctx); ctx.stats = mockSessionStats(ctx); state.codexSessionContexts[sessionId] = ctx;
        const target = state.codexSessions.find((i) => i.id === sessionId);
        if (target) Object.assign(target, { title: ctx.title, cwd: ctx.cwd, modelProvider: ctx.modelProvider, archived: ctx.archived, updatedAtMs: ctx.updatedAtMs });
        return { success: true, sessionId, backupPath: `C:\\Users\\Mock\\.codex\\backups\\session-context-edits\\session-${sessionId}`, message: 'Session context updated in Mock' };
      }
      case 'delete_codex_sessions': {
        const req = asObject(payload.request); const ids = asArray(req.sessionIds).map(String);
        state.codexSessions = state.codexSessions.filter((s) => !ids.includes(s.id));
        return { results: ids.map((id) => ({ sessionId: id, status: 'deleted', message: 'Deleted by Browser Mock', backupPath: req.skipBackup ? null : 'C:\\Users\\Mock\\.codex\\backups\\mock.zip' })), deletedCount: ids.length, failedCount: 0 };
      }
      case 'set_codex_remote_compaction': { const c = state.agentStatuses.find((s) => s.id === 'codex'); if (c) c.codexRemoteCompaction = Boolean(payload.enabled); return {}; }
      case 'set_codex_openai_provider': { const c = state.agentStatuses.find((s) => s.id === 'codex'); if (c) c.codexOpenaiProvider = Boolean(payload.enabled); return createActionResult(payload); }
      case 'get_codex_history_status': {
        const targetProvider = state.agentStatuses.find((s) => s.id === 'codex')?.codexOpenaiProvider ? 'openai' : 'cpa-gui';
        return { targetProvider };
      }
      case 'repair_codex_session_metadata':
        emit('codex-session-repair-progress', { phase: 'complete', percent: 100, processed: state.codexSessions.length, total: state.codexSessions.length });
        return { targetProvider: state.agentStatuses.find((s) => s.id === 'codex')?.codexOpenaiProvider ? 'openai' : 'cpa-gui', checkedFiles: state.codexSessions.length, unresolvedFiles: [], mismatchedRows: 0, changedRolloutFiles: 2, sqliteRowsUpdated: 2, skippedLockedFiles: [], backupPath: 'C:\\Users\\Mock\\.codex\\backups\\repair.zip', encryptedContentWarning: null, warnings: [] };
      case 'preview_codex_session_index_cleanup': return { snapshotSha256: 'mock-snapshot-sha256', candidates: [{ id: 'stale-thread-1', threadName: 'Missing session', updatedAt: isoHoursAgo(72) }] };
      case 'apply_codex_session_index_cleanup': return { prunedEntries: asArray(asObject(payload.request).threadIds).length, backupPath: 'C:\\Users\\Mock\\.codex\\backups\\index.json' };

      case 'get_codex_cli_daemon_running': return true;
      case 'get_lan_ipv4': return mockLanIpv4 ? [mockLanIpv4] : [];
      case 'reverse_proxy_get_state': return reverseProxyState();
      case 'reverse_proxy_apply':
      case 'reverse_proxy_start': {
        const next = asObject(payload.config);
        reverseProxyConfig = { enabled: command === 'reverse_proxy_start' ? true : Boolean(next.enabled), listenHost: readString(next.listenHost) || '0.0.0.0', listenPort: readNumber(next.listenPort, 443), targetPort: readNumber(next.targetPort, state.coreConfig.port), certPath: readString(next.certPath), keyPath: readString(next.keyPath) };
        if ((reverseProxyRunning = reverseProxyConfig.enabled)) updateCoreConfig(state, { settings: { host: '127.0.0.1' } });
        return reverseProxyState();
      }
      case 'reverse_proxy_stop': reverseProxyConfig.enabled = reverseProxyRunning = false; return reverseProxyState();

      case 'list_mcp_servers': return clone(mcpServers);
      case 'save_mcp_server': {
        const incoming = asObject(payload.server); const name = readString(incoming.name).trim();
        if (!name) throw new Error('Server name cannot be empty');
        const saved = normalizeMcpServer(incoming, `mcp-${name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'server'}`, name);
        const idx = mcpServers.findIndex((i) => i.id === saved.id);
        if (idx >= 0) mcpServers[idx] = saved; else mcpServers.push(saved); return clone(saved);
      }
      case 'delete_mcp_server': mcpServers = mcpServers.filter((i) => i.id !== readString(payload.id)); return null;
      case 'set_mcp_server_enabled': { const t = mcpServers.find((i) => i.id === readString(payload.id)); if (t) t.enabled = Boolean(payload.enabled); return null; }
      case 'sync_mcp_server_to_openclaw': return 'C:\\Users\\Mock\\.openclaw\\openclaw.json';
      case 'export_mcp_servers_json': return JSON.stringify({ mcpServers: Object.fromEntries(mcpServers.map((s) => [s.name, { type: s.transport, ...(s.command ? { command: s.command } : {}), ...(s.args.length ? { args: s.args } : {}), ...(Object.keys(s.env).length ? { env: s.env } : {}), ...(s.url ? { url: s.url } : {}), ...(Object.keys(s.headers).length ? { headers: s.headers } : {}) }])) }, null, 2);
      case 'import_mcp_servers_json': {
        const parsed = asObject(JSON.parse(readString(payload.raw) || '{}')); let added = 0; let updated = 0;
        for (const [name, raw] of Object.entries(asObject(parsed.mcpServers ?? parsed))) {
          const existing = mcpServers.find((i) => i.name.toLowerCase() === name.toLowerCase());
          const next = normalizeMcpServer(asObject(raw), existing?.id ?? `mcp-${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`, name);
          if (existing) { Object.assign(existing, next); updated += 1; } else { mcpServers.push(next); added += 1; }
        }
        return { added, updated, skipped: 0, errors: [] };
      }
      case 'list_skills': return mockSkills.map(({ body: _body, ...skill }) => clone(skill));
      case 'get_skill_detail': { const s = mockSkills.find((i) => i.path === readString(payload.path)) ?? mockSkills[0]; if (!s) throw new Error('Skill not found'); return { entry: clone({ ...s, body: undefined }), body: s.body }; }
      case 'set_skill_enabled': { const s = mockSkills.find((i) => i.path === readString(payload.path)); if (s) s.enabled = Boolean(payload.enabled); return null; }

      case 'antigravity_bridge_get_status': case 'antigravity_bridge_save_settings': case 'antigravity_bridge_add_models':
      case 'antigravity_bridge_update_model': case 'antigravity_bridge_remove_model': case 'antigravity_bridge_download_electron':
      case 'antigravity_bridge_build_copy': case 'antigravity_bridge_remove_copy': case 'antigravity_bridge_launch_copy':
      case 'antigravity_bridge_merge_history_to_original': return buildBridgeStatus(command, payload);
      case 'antigravity_bridge_discover_models': return [{ id: 'claude-opus-4-6', contextTokens: 200000 }, { id: 'gpt-5.4', reasoningEfforts: ['none', 'low', 'medium', 'high', 'xhigh'], contextTokens: 400000 }, { id: 'gemini-2.5-pro', contextTokens: 1000000 }];
      case 'antigravity_bridge_test_model': { const tools = readString(payload.mode) === 'tools'; return { ok: true, mode: tools ? 'tools' : 'chat', wireUsed: 'chat_completions', message: tools ? 'Tool call and result roundtrip succeeded.' : 'OK', responsePreview: 'OK', latencyMs: 120 }; }
      case 'antigravity_bridge_get_diagnostics': return bridgeDiagnostics();
      case 'get_runtime_capabilities': return { mode: 'desktop', canOpenLocalBrowser: true, canOpenFileManager: true, canLaunchDesktopApps: true, canSelfUpdate: true, supportsNativePluginWebview: true, supportsNativeDialog: true, supportsTray: true, supportsAutostart: true, supportsWindowMaterial: true, appVersion: '0.0.0-mock', dataDir: '/mock/data' };
      case 'browse_server_path': return { currentPath: readString(payload.path) || '/mock/data', parentPath: '/mock', entries: [{ name: 'certs', path: '/mock/data/certs', isDir: true, size: null }, { name: 'config.yaml', path: '/mock/data/config.yaml', isDir: false, size: 1024 }] };
      case 'resolve_plugin_entry_path': return `/v0/resource/plugins/${encodeURIComponent(readString(payload.pluginId) || 'demo')}/index.html`;
      case 'forget_cpa_instance': return { remoteActive: false, remoteSelected: false, endpoint: null, savedEndpoints: [], needsRepair: false, revision: 0 };
      default:
        if (command.startsWith('plugin:window|') || command.startsWith('plugin:webview|')) return null;
        console.warn(`[Browser Mock] Command not implemented: ${command}`, rawPayload);
        throw new Error(`Browser Mock command not implemented: ${command}`);
    }
  };

  return { scenario, invoke };
}
