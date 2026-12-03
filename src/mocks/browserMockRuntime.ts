import { isThemeSelection, type ThemeSelection } from '../themes/types';
import type { AppUpdateInfo } from '../services/appUpdates';
import { defaultAutoUpdateSettings, validateAutoUpdateSettings, type AutoUpdateStatus, type AutoUpdateSettings } from '../services/autoUpdate';
import { applyTemplateChanges, readTemplatePath, sameTemplateValue, type TemplateConfigChange } from '../services/templateConfig';
import { requestBucketRangeLabel } from '../services/authFileRequests';
import { createPluginMock, type PluginWebviewMockState } from './pluginMock';
import { createAccountSwitchMock } from './accountSwitchMock';
import { createRankingMock } from './rankingMock';
import type { RankingBoard, RankingPeriod } from '../types/ranking';
import { createQuotaMock, createQuotaMockFiles } from './quotaMock';
import { normalizeAuthFileTags } from '../services/authFiles';
import { hasDeepSeekArgumentConflict, parseAgentLaunchArguments } from '../services/agentLaunchArguments';
import { DEFAULT_ACP_POOL_SETTINGS, type AcpAccountRuntime, type AcpPoolSettings, type AcpStatus } from '../services/acp';
import type { UsageQuery } from '../services/usage';
import { filterMockUsage, mockUsageAnalysis, mockUsageOverview, mockUsagePricing } from './usageMock';
import { initialMockConfigYaml } from './configDocumentFixture';
import type { ConfigDocument, KeyRemark } from '../services/configDocument';




export type BrowserMockScenario = 'running' | 'stopped' | 'empty' | 'error';
export type BrowserMockMode = BrowserMockScenario | 'off';

type JsonObject = Record<string, unknown>;
type EmitMockEvent = (event: string, payload: unknown) => void;

export type BrowserMockOptions = {
  mode: BrowserMockMode;
  delayMs: number;
};

export type BrowserMockRuntime = {
  scenario: BrowserMockScenario;
  invoke: (command: string, payload?: unknown) => Promise<unknown>;
};

export type BrowserMockNetworkOptions = {
  host?: string;
  lanIp?: string | null;
};

const SCENARIOS = new Set<BrowserMockScenario>(['running', 'stopped', 'empty', 'error']);
const BUNDLED_CORE = { version: '7.3.15', assetName: 'CLIProxyAPI_7.3.15_windows_amd64.zip' };
const MOCK_CUSTOM_THEME = {
  schemaVersion: 1,
  id: 'harbor-dark',
  name: { en: 'Harbor', 'zh-CN': '港湾', ja: 'ハーバー' },
  description: { en: 'Deep teal surfaces with a sea-glass accent', 'zh-CN': '深青底色与海玻璃色点缀', ja: '深い青緑とシーグラスのアクセント' },
  appearance: 'dark',
  windowBackground: '#0E1A1F',
  tokens: {
    workspaceBackground: '#0E1A1F', surface: '#14242B', softSurface: '#1A2E36', hoverBackground: '#213842',
    textPrimary: '#E6F1F2', textSecondary: '#B7CACD', textTertiary: '#8FA7AB', textMuted: '#7D959A',
    border: '#2A434C', borderSubtle: '#1F353D', accent: '#6FD3C1', accentStrong: '#8FE0D1',
    accentSoft: '#1D3B3A', accentContrast: '#0E1A1F', sidebarBackground: '#0B151A', popoverBackground: '#14242B',
  },
};
const PROVIDER_SECTIONS = [
  'gemini-api-key',
  'interactions-api-key',
  'vertex-api-key',
  'codex-api-key',
  'claude-api-key',
  'xai-api-key',
  'meta-api-key',
  'openai-compatibility',
] as const;
type ProviderSection = (typeof PROVIDER_SECTIONS)[number];
const V8_PROVIDER_BY_SECTION = {
  'gemini-api-key': 'gemini',
  'interactions-api-key': 'interactions',
  'vertex-api-key': 'vertex',
  'codex-api-key': 'codex',
  'claude-api-key': 'claude',
  'xai-api-key': 'xai',
  'meta-api-key': 'meta',
  'openai-compatibility': 'openai-compatibility',
} as const;
const SHARED_PROVIDER_FIELDS = new Set([
  'priority', 'prefix', 'proxy-url', 'headers', 'models', 'excluded-models',
  'disable-cooling', 'request-retry', 'request-scoped-errors',
]);

const clone = <Value,>(value: Value): Value => structuredClone(value);
const sleep = (delayMs: number) => delayMs > 0
  ? new Promise<void>((resolve) => globalThis.setTimeout(resolve, delayMs))
  : Promise.resolve();

const asObject = (value: unknown): JsonObject => (
  typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value as JsonObject
    : {}
);

const asArray = (value: unknown): unknown[] => Array.isArray(value) ? value : [];
const readString = (value: unknown) => typeof value === 'string' ? value : '';
const readNumber = (value: unknown, fallback = 0) => {
  const parsed = typeof value === 'number' ? value : Number(value);
  return Number.isFinite(parsed) ? parsed : fallback;
};

function groupProviderRecords(section: ProviderSection, records: JsonObject[]): JsonObject[] {
  return records.map((record, index) => {
    if (section === 'openai-compatibility') {
      const group: JsonObject = { ...clone(record), keys: asArray(record['api-key-entries']).map((item) => clone(asObject(item))) };
      delete group['api-key-entries'];
      return group;
    }
    const group: JsonObject = { name: readString(record.name).trim() || `${V8_PROVIDER_BY_SECTION[section]}-${index + 1}` };
    const key: JsonObject = {};
    Object.entries(record).forEach(([field, value]) => {
      if (field === 'base-url' || SHARED_PROVIDER_FIELDS.has(field)) group[field] = clone(value);
      else key[field] = clone(value);
    });
    group.keys = [key];
    return group;
  });
}

const isoHoursAgo = (hours: number) => new Date(Date.now() - hours * 60 * 60 * 1000).toISOString();
export function resolveBrowserMockOptions(
  search: string,
  storedScenario?: string | null,
): BrowserMockOptions {
  const params = new URLSearchParams(search);
  const requested = params.get('mock');
  const mode: BrowserMockMode = requested === 'off'
    ? 'off'
    : SCENARIOS.has(requested as BrowserMockScenario)
      ? requested as BrowserMockScenario
      : SCENARIOS.has(storedScenario as BrowserMockScenario)
        ? storedScenario as BrowserMockScenario
        : 'running';
  const delay = Number(params.get('mockDelay') ?? 0);
  return {
    mode,
    delayMs: Number.isFinite(delay) ? Math.max(0, Math.min(5_000, Math.round(delay))) : 0,
  };
}

type BrowserMockState = ReturnType<typeof createState>;

function createCoreStatus(scenario: BrowserMockScenario) {
  const installed = scenario !== 'empty';
  const running = scenario === 'running';
  return {
    installed,
    running,
    ready: running,
    starting: false,
    managed: running,
    processId: running ? 42817 : null,
    currentVersion: installed ? '7.3.15' : null,
    installDir: 'C:\\EasyCLIProxyAPI\\cpa-core',
    binaryPath: installed ? 'C:\\EasyCLIProxyAPI\\cpa-core\\cli-proxy-api.exe' : null,
    message: running ? 'Browser Mock core is running' : installed ? 'Browser Mock core is stopped' : 'Browser Mock core is not installed',
  };
}

function createUsageEvents() {
  const models = ['gpt-5.2-codex', 'claude-sonnet-4-6', 'gemini-3-pro'];
  const longError = 'Mock upstream rate limit exceeded: this preview account reached its per-minute request allowance while several parallel jobs were active. The proxy retried the request three times, but every attempt received HTTP 429. Retry after 45 seconds or reduce the number of concurrent requests. If this keeps happening, check the provider quota and the client retry policy. Diagnostic context: route=/v1/responses, attempt=3/3, window=60s, trace=preview_long_error_0123456789abcdefghijklmnopqrstuvwxyz_0123456789abcdefghijklmnopqrstuvwxyz.';
  const recentEvents = Array.from({ length: 18 }, (_, index) => {
    const failed = index === 5 || index === 13;
    const input = 12_400 + index * 2_850;
    const output = failed ? 0 : 3_200 + index * 410;
    const reasoning = failed ? 0 : 960 + index * 110;
    const cacheRead = index % 3 === 0 ? 4_200 : 0;
    return {
      id: `mock-event-${index + 1}`,
      row_id: String(index + 1),
      timestamp: isoHoursAgo(index < 5 ? (index + 1) / 450 : index / 2),
      latency_ms: 620 + index * 47,
      ttft_ms: failed ? null : 180 + index * 9,
      source: index % 2 === 0 ? 'codex' : 'claude-code',
      source_display: index % 2 === 0 ? 'Codex' : 'Claude Code',
      failed,
      canceled: index === 9,
      failure_status: failed ? 429 : 0,
      failure_body: index === 5 ? longError : failed ? 'Mock rate limit exceeded' : '',
      provider: ['openai-oauth', 'claude-oauth', 'gemini-api'][index % 3],
      auth_index: ['mock-codex-1', 'mock-claude-1', 'mock-gemini-runtime'][index % 3],
      auth_type: index % 3 === 2 ? 'api-key' : 'oauth',
      client_agent: ['codex', 'claude-code', 'gemini-cli'][index % 3],
      request_id: `mock-request-${index + 1}`,
      response_model: models[index % models.length],
      model: models[index % models.length],
      alias: '',
      reasoning_effort: index < 3 ? 'medium' : index % 2 === 0 ? 'high' : 'medium',
      service_tier: index === 0 ? 'priority' : index === 1 ? 'fast' : index === 2 ? 'default' : 'auto',
      response_service_tier: index === 0 ? 'priority' : index === 1 ? 'fast' : 'default',
      endpoint: ['/v1/responses', '/v1/messages', '/v1/chat/completions'][index % 3],
      api_key_hash: 'mock-key-hash',
      api_key_display: 'sk-mock••••••••2026',
      api_key_remark: 'Browser Mock key',
      tokens: {
        input_tokens: input,
        output_tokens: output,
        reasoning_tokens: reasoning,
        cache_read_tokens: cacheRead,
        cache_creation_tokens: 0,
        total_tokens: input + output,
      },
    };
  });

  // Multi-window historical records across current and previous 5h/daily/weekly/monthly cycles.
  const windowSeeds: Array<{
    authIndex: string;
    provider: string;
    source: string;
    sourceDisplay: string;
    model: string;
    endpoint: string;
    hoursAgo: number[];
    inputBase: number;
    outputBase: number;
  }> = [
    {
      authIndex: 'mock-codex-1',
      provider: 'openai-oauth',
      source: 'codex',
      sourceDisplay: 'Codex',
      model: 'gpt-5.2-codex',
      endpoint: '/v1/responses',
      hoursAgo: [0.6, 1.4, 2.2, 4.8, 6.2, 7.1, 26, 54, 110, 148, 196],
      inputBase: 148_000,
      outputBase: 32_000,
    },
    {
      authIndex: 'mock-claude-1',
      provider: 'claude-oauth',
      source: 'claude-code',
      sourceDisplay: 'Claude Code',
      model: 'claude-sonnet-4-6',
      endpoint: '/v1/messages',
      hoursAgo: [0.4, 1.1, 1.8, 3.6, 5.8, 7.4, 30, 68, 124, 182],
      inputBase: 112_000,
      outputBase: 26_000,
    },
    {
      authIndex: 'mock-codex-exhausted',
      provider: 'openai-oauth',
      source: 'codex',
      sourceDisplay: 'Codex',
      model: 'gpt-5.2-codex',
      endpoint: '/v1/responses',
      hoursAgo: [0.3, 0.9, 1.7, 2.8, 3.5, 5.4, 6.9, 36, 84, 152, 210],
      inputBase: 260_000,
      outputBase: 58_000,
    },
    {
      authIndex: 'mock-antigravity-team-with-a-long-account-name',
      provider: 'antigravity',
      source: 'antigravity-cli',
      sourceDisplay: 'Antigravity CLI',
      model: 'gemini-3-pro',
      endpoint: '/v1/chat/completions',
      hoursAgo: [0.5, 1.5, 5.6, 42, 136],
      inputBase: 94_000,
      outputBase: 21_000,
    },
    {
      authIndex: 'mock-antigravity-team-with-a-long-account-name',
      provider: 'antigravity',
      source: 'antigravity-cli',
      sourceDisplay: 'Antigravity CLI',
      model: 'claude-sonnet-4-6',
      endpoint: '/v1/messages',
      hoursAgo: [0.7, 1.6, 6.1, 48, 142],
      inputBase: 135_000,
      outputBase: 29_000,
    },
    {
      authIndex: 'mock-kimi-personal',
      provider: 'kimi',
      source: 'kimi-code',
      sourceDisplay: 'Kimi Code',
      model: 'kimi-k2-5',
      endpoint: '/v1/chat/completions',
      hoursAgo: [0.8, 2.4, 6.5, 38, 130, 260],
      inputBase: 88_000,
      outputBase: 19_000,
    },
    {
      authIndex: 'mock-xai-subscription',
      provider: 'xai',
      source: 'grok-build',
      sourceDisplay: 'Grok Build',
      model: 'grok-code',
      endpoint: '/v1/chat/completions',
      hoursAgo: [1.2, 4.5, 28, 76, 168],
      inputBase: 76_000,
      outputBase: 18_000,
    },
    {
      authIndex: 'mock-devin-team',
      provider: 'devin',
      source: 'opencode',
      sourceDisplay: 'OpenCode',
      model: 'claude-sonnet-4-6',
      endpoint: '/v1/messages',
      hoursAgo: [1.0, 3.8, 14, 32, 92, 176],
      inputBase: 92_000,
      outputBase: 22_000,
    },
  ];

  let nextId = recentEvents.length + 1;
  const historicalEvents = windowSeeds.flatMap((seed) =>
    seed.hoursAgo.map((hours, offset) => {
      const id = nextId++;
      const input = seed.inputBase + offset * 14_500;
      const output = seed.outputBase + offset * 3_200;
      const cacheRead = Math.round(input * 0.35);
      return {
        id: `mock-window-event-${id}`,
        row_id: String(id),
        timestamp: isoHoursAgo(hours),
        latency_ms: 740 + offset * 55,
        ttft_ms: 210 + offset * 12,
        source: seed.source,
        source_display: seed.sourceDisplay,
        failed: false,
        canceled: false,
        failure_status: 0,
        failure_body: '',
        provider: seed.provider,
        auth_index: seed.authIndex,
        auth_type: 'oauth',
        client_agent: seed.source,
        request_id: `mock-window-req-${id}`,
        response_model: seed.model,
        model: seed.model,
        alias: '',
        reasoning_effort: 'medium',
        service_tier: 'default',
        response_service_tier: 'default',
        endpoint: seed.endpoint,
        api_key_hash: 'mock-key-hash',
        api_key_display: 'sk-mock••••••••2026',
        api_key_remark: 'Browser Mock key',
        tokens: {
          input_tokens: input,
          output_tokens: output,
          reasoning_tokens: Math.round(output * 0.25),
          cache_read_tokens: cacheRead,
          cache_creation_tokens: 0,
          total_tokens: input + output,
        },
      };
    }),
  );

  return [...recentEvents, ...historicalEvents].sort(
    (left, right) => Date.parse(right.timestamp) - Date.parse(left.timestamp),
  );
}

function createAgentStatuses() {
  const ids = [
    ['claude-code', 'Claude Code'],
    ['claude-desktop', 'Claude Desktop'],
    ['codex', 'Codex'],
    ['opencode', 'OpenCode'],
    ['openclaw', 'OpenClaw'],
    ['hermes', 'Hermes Agent'],
    ['deepseek-harness', 'DeepSeek Harness'],
    ['zcode', 'ZCode'],
    ['workbuddy', 'WorkBuddy'],
    ['antigravity-cli', 'Antigravity CLI'],
    ['copilot-cli', 'Copilot CLI'],
    ['vscode-copilot', 'VSCode Copilot'],
    ['kimi-code', 'Kimi Code'],
    ['grok-build', 'Grok Build'],
    ['omp', 'Oh My Pi'],
    ['pi', 'Pi'],
  ] as const;
  const claudeMappings = {
    opus: 'claude-opus-4-6',
    sonnet: 'claude-sonnet-4-6',
    haiku: 'claude-haiku-4-5',
    fable: 'claude-opus-4-6',
    fable1m: false,
    opus1m: false,
    sonnet1m: false,
    haiku1m: false,
    maxContextTokens: 200_000,
    autoCompactPct: 90,
    disableAutoCompact: false,
    manageDefaultModel: false,
    manageSubagentModel: false,
    startupModel: 'opus',
    subagentModel: '',
  };
  return ids.map(([id, name], index) => ({
    id,
    name,
    supportedPlatform: true,
    installed: id !== 'openclaw',
    pluginInstalled: id === 'pi',
    launchTargets: id === 'codex' || id === 'opencode'
      ? [
          { id: 'app', label: 'Desktop App', detail: 'Browser Mock desktop entry point' },
          { id: 'cli', label: 'CLI', detail: 'Browser Mock command-line entry point' },
        ]
      : [{ id: id === 'claude-desktop' || id === 'vscode-copilot' ? 'app' : 'cli', label: 'Launch', detail: 'Browser Mock launch target' }],
    version: `1.${index + 4}.0`,
    cliVersion: id === 'claude-desktop' ? null : `1.${index + 4}.0`,
    appVersion: id === 'claude-desktop' ? '0.12.8' : null,
    pluginVersion: id === 'pi' ? '0.4.2' : null,
    configExists: true,
    configValid: true,
    configured: id !== 'openclaw',
    connectionState: id === 'openclaw' ? 'not-configured' : 'configured',
    configurationSynchronized: true,
    currentModel: id.startsWith('claude') ? 'claude-sonnet-4-6' : 'gpt-5.2-codex',
    currentApiKey: 'mock-key-1',
    oauthConfiguration: id === 'codex',
    codexNativeOauth: false,
    codexOpenaiProvider: false,
    codexRemoteCompaction: false,
    modificationEnabled: id !== 'openclaw',
    modificationState: id === 'openclaw' ? 'unconfigured' : 'applied',
    backupAvailable: true,
    appliedModel: id.startsWith('claude') ? 'claude-sonnet-4-6' : 'gpt-5.2-codex',
    claudeCodeModelMappings: id === 'claude-code' ? clone(claudeMappings) : null,
    claudeDesktopModelMappings: id === 'claude-desktop'
      ? {
          ...clone(claudeMappings),
          desktopModels: [
            { id: 'claude-opus-5-cpa', alias: 'Claude Opus', model: 'claude-opus-4-6', enabled: true },
            { id: 'claude-sonnet-5-cpa', alias: 'Claude Sonnet', model: 'claude-sonnet-4-6', enabled: true },
            { id: 'claude-haiku-4-5-cpa', alias: 'Claude Haiku', model: 'claude-haiku-4-5', enabled: true },
          ],
        }
      : null,
    warnings: id === 'openclaw' ? ['Mock: configuration has not been applied'] : [],
    error: null,
  }));
}

function createState(scenario: BrowserMockScenario) {
  const events = createUsageEvents();
  const authFiles: JsonObject[] = [
    {
      name: 'codex-personal.json',
      tags: ['personal'],
      provider: 'codex',
      type: 'codex',
      source: 'file',
      path: 'C:\\EasyCLIProxyAPI\\oauth\\codex-personal.json',
      auth_index: 'mock-codex-1',
      account_id: 'acct_mock_codex',
      email: 'codex.mock@example.com',
      status: 'active',
      disabled: false,
      priority: 0,
      success: 138,
      failed: 4,
      modtime: Date.now() - 20 * 60_000,
      recent_requests: Array.from({ length: 20 }, (_, index) => ({
        time: requestBucketRangeLabel(new Date(Date.now() - (19 - index) * 600_000)),
        success: 3 + index % 4,
        failed: index % 8 === 0 ? 1 : 0,
      })),
      excluded_models: [],
    },
    {
      name: 'claude-team.json',
      tags: ['team', 'production'],
      provider: 'claude',
      type: 'anthropic',
      source: 'file',
      path: 'C:\\EasyCLIProxyAPI\\oauth\\claude-team.json',
      auth_index: 'mock-claude-1',
      email: 'claude.mock@example.com',
      status: 'active',
      disabled: false,
      priority: 0,
      success: 92,
      failed: 1,
      modtime: Date.now() - 45 * 60_000,
      excluded_models: ['claude-legacy-*'],
    },
    ...createQuotaMockFiles(),
    {
      name: 'gemini-runtime',
      provider: 'gemini',
      type: 'gemini',
      source: 'runtime',
      runtime_only: true,
      auth_index: 'mock-gemini-runtime',
      disabled: false,
      success: 27,
      failed: 0,
    },
  ];
  const legacyProviderConfig: Record<ProviderSection, JsonObject[]> = {
    'interactions-api-key': [],
    'vertex-api-key': [],
    'xai-api-key': [],
    'meta-api-key': [],
    'codex-api-key': [
      {
        name: 'Codex Direct',
        'api-key': 'sk-mock-codex-direct',
        'base-url': 'https://api.openai.com/v1',
        priority: 10,
        models: [
          { name: 'gpt-5.2-codex', alias: 'codex-latest', thinking: { levels: ['low', 'medium', 'high', 'xhigh'] } },
          { name: 'gpt-5.1-codex', thinking: { levels: ['low', 'medium', 'high'] } },
        ],
      },
      {
        name: 'DeepSeek',
        'api-key': 'sk-mock-deepseek',
        'base-url': 'https://api.deepseek.com',
        priority: 20,
        models: [
          { name: 'deepseek-chat' },
          { name: 'deepseek-reasoner', thinking: { levels: ['high'] } },
        ],
      },
    ],
    'claude-api-key': [{
      name: 'Claude Direct',
      'api-key': 'sk-ant-mock-claude',
      'base-url': 'https://api.anthropic.com',
      models: [
        { name: 'claude-opus-4-6' },
        { name: 'claude-sonnet-4-6' },
        { name: 'claude-haiku-4-5' },
      ],
    }],
    'gemini-api-key': [{
      name: 'Gemini AI Studio',
      'api-key': 'AIza-mock-gemini',
      'base-url': 'https://generativelanguage.googleapis.com',
      models: [{ name: 'gemini-3-pro' }, { name: 'gemini-3-flash' }],
    }],
    'openai-compatibility': [{
      name: 'Mock OpenAI Compatible',
      'base-url': 'https://mock-provider.example.com/v1',
      'api-key-entries': [
        { 'api-key': 'sk-mock-compatible-a', 'auth-index': 'mock-compatible-a' },
        { 'api-key': 'sk-mock-compatible-b', 'auth-index': 'mock-compatible-b' },
      ],
      models: [
        { name: 'mock-large', alias: 'mock-default' },
        { name: 'mock-fast' },
      ],
      priority: 30,
      disabled: false,
    }],
  };
  return {
    scenario,
    managementSecretKey: 'webui-mock-preview-0123456789abcdef0123456789abcdef',
    coreStatus: createCoreStatus(scenario),
    guiSettings: {
      host: '127.0.0.1',
      port: 8317,
      runOnStartup: true,
      closeBehavior: 'ask',
    },
    coreConfig: {
      apiKeys: [
        { apiKey: 'sk-browser-mock-2026', remark: 'Browser Mock key' },
        { apiKey: 'sk-browser-demo-secondary', remark: 'Secondary demo key' },
      ],
      debug: false,
      commercialMode: false,
      loggingToFile: true,
      logsMaxTotalSizeMb: 256,
      errorLogsMaxFiles: 10,
      usageStatisticsEnabled: true,
      redisUsageQueueRetentionSeconds: 60,
      requestLog: false,
      pluginsEnabled: false,
      managementSecretConfigured: true,
      managementSecretIsLegacyDefault: false,
      managementSecretReadable: true,
      managementSecretMasked: 'we••••••ef' as string | null,
      host: '127.0.0.1',
      port: 8317,
      allowLan: false,
      routingStrategy: 'round-robin',
      proxyUrl: '',
      proxyOverride: false,
      routingSessionAffinity: true,
      routingSessionAffinityTtl: '30m',
      disableCooling: false,
      requestRetry: 3,
      maxRetryCredentials: 0,
      maxRetryInterval: 30,
      streamingBootstrapRetries: 0,
    },
    extendedConfig: {
      'config-version': 8,
      server: { host: '127.0.0.1', port: 8317, 'commercial-mode': false, tls: { enable: false, cert: '', key: '' } },
      management: { 'allow-remote': false, 'disable-control-panel': false },
      routing: {
        strategy: 'round-robin', 'session-affinity': true, 'session-affinity-ttl': '30m',
        retry: { 'request-retry': 3, 'max-retry-credentials': 0, 'max-retry-interval': 30 },
        cooldown: { 'disable-cooling': false },
      },
      requests: { 'proxy-url': '', streaming: { 'bootstrap-retries': 0 } },
      observability: { logs: { debug: false, 'logging-to-file': true, 'logs-max-total-size-mb': 256, 'error-logs-max-files': 10 }, usage: { 'usage-statistics-enabled': true, 'redis-usage-queue-retention-seconds': 60 } },
    } as JsonObject,
    softwareSettings: {
      closeBehavior: 'ask',
      autostartEnabled: false,
      startCoreOnLaunch: true,
      silentStartEnabled: false,
      defaultTerminal: 'auto',
      availableTerminals: [
        { id: 'auto', label: 'Automatic selection' },
        { id: 'windows-terminal', label: 'Windows Terminal' },
        { id: 'powershell', label: 'PowerShell' },
      ],
    },
    tlsSettings: { enabled: false, cert: '', key: '' },
    sensitiveWords: {
      antigravitySensitiveWords: ['internal-only', 'mock-secret'],
      devinSensitiveWords: ['private-repository'],
      antigravitySensitiveWordsReplace: { Codex: 'Assistant' } as Record<string, string>,
      devinSensitiveWordsReplace: {} as Record<string, string>,
    },
    appUpdateInfo: {
      currentVersion: '0.2.97',
      latestVersion: '0.3.0',
      latestSeriesVersion: '0.3.0',
      installedSeries: 'stable',
      comparisonNewer: true,
      updateAvailable: true,
      releaseUrl: 'https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest',
      releaseNotes: {
        'zh-CN': '## Browser Mock 更新示例\n\n- 新增界面调试模式\n- 改进启动体验',
        en: '## Browser Mock release\n\n- Added UI mock mode',
      },
      skippedReleaseNotes: [{ version: '0.2.98', releaseNotes: {
        'zh-CN': '## 修复\n\n- 改进版本检查的稳定性',
        en: '## Fixed\n\n- Improved update check reliability',
      } }],
      publishedAt: isoHoursAgo(18),
      installAvailable: true,
      currentBuildAt: null,
      latestBuildAt: null,
      autoUpdateSupported: true,
      preserveCoreSupported: true,
      downloadUrl: 'https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v0.3.0/EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip',
      downloadFileName: 'EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip',
      downloadSizeBytes: 48 * 1024 * 1024,
      unsupportedReason: null,
      updateChannel: 'stable',
    } as AppUpdateInfo,
    appUpdateTask: {
      running: false,
      cancellable: false,
      phase: 'idle',
      targetVersion: null,
      downloadedBytes: 0,
      totalBytes: null,
      percent: null,
      message: null,
    },
    coreLatest: { version: '7.3.16', assetName: 'CLIProxyAPI_7.3.16_windows_amd64.zip' },
    coreVersions: [
      { version: '7.3.16', assetName: 'CLIProxyAPI_7.3.16_windows_amd64.zip', prerelease: false },
      { version: '7.3.15', assetName: 'CLIProxyAPI_7.3.15_windows_amd64.zip', prerelease: false },
      { version: '7.3.14', assetName: 'CLIProxyAPI_7.3.14_windows_amd64.zip', prerelease: false },
    ],
    coreInstallTask: {
      running: false,
      cancellable: false,
      phase: 'idle',
      downloaded: 0,
      total: null,
      percent: null,
      message: null,
      result: null,
    },
    versionSource: { source: 'github', gitcodeAvailable: true, customMirrors: ['https://gh-proxy.example.com/'] },
    autoUpdate: { settings: { ...defaultAutoUpdateSettings }, phase: 'disabled',
      target: null, version: null, error: null } as AutoUpdateStatus,
    // Native groups are authoritative; legacy routes only adapt their own view.
    providerConfig: Object.fromEntries(PROVIDER_SECTIONS.map((section) => [
      section, scenario === 'empty' ? [] : groupProviderRecords(section, legacyProviderConfig[section]),
    ])) as Record<ProviderSection, JsonObject[]>,
    authFiles: scenario === 'empty' ? [] : authFiles,
    quotaApiCall: createQuotaMock(),
    oauthExcludedModels: { codex: [], claude: ['claude-legacy-*'], gemini: [] } as Record<string, string[]>,
    oauthSessions: new Map<string, string>(),
    usageEvents: events,
    usagePrices: [
      {
        model: 'gpt-5.2-codex', prompt: 1.25, completion: 10, cacheRead: 0.125, cacheCreation: 0,
        promptConfigured: true, completionConfigured: true, cacheReadConfigured: true, cacheCreationConfigured: false,
        source: 'mock', sourceModelId: 'gpt-5.2-codex', updatedAtMs: Date.now(),
      },
      {
        model: 'claude-sonnet-4-6', prompt: 3, completion: 15, cacheRead: 0.3, cacheCreation: 3.75,
        promptConfigured: true, completionConfigured: true, cacheReadConfigured: true, cacheCreationConfigured: true,
        source: 'mock', sourceModelId: 'claude-sonnet-4-6', updatedAtMs: Date.now(),
      },
      {
        model: 'gemini-3-pro', prompt: 1.25, completion: 10, cacheRead: 0.3, cacheCreation: 0,
        promptConfigured: true, completionConfigured: true, cacheReadConfigured: true, cacheCreationConfigured: false,
        source: 'mock', sourceModelId: 'gemini-3-pro', updatedAtMs: Date.now(),
      },
      {
        model: 'kimi-k2-5', prompt: 0.6, completion: 2.5, cacheRead: 0.15, cacheCreation: 0,
        promptConfigured: true, completionConfigured: true, cacheReadConfigured: true, cacheCreationConfigured: false,
        source: 'mock', sourceModelId: 'kimi-k2-5', updatedAtMs: Date.now(),
      },
      {
        model: 'grok-code', prompt: 0.2, completion: 1.5, cacheRead: 0.05, cacheCreation: 0,
        promptConfigured: true, completionConfigured: true, cacheReadConfigured: true, cacheCreationConfigured: false,
        source: 'mock', sourceModelId: 'grok-code', updatedAtMs: Date.now(),
      },
    ],
    usageStorage: { maxDatabaseSizeMb: 512, databaseSizeBytes: 84 * 1024 * 1024, totalRecords: events.length, deletedRecords: 0 },
    agentStatuses: createAgentStatuses(),
    deepSeekStatus: {
      running: false,
      pid: null as number | null,
      mode: null as string | null,
    },
    thinkingAliases: [
      {
        position: { section: 'oauth-model-alias', providerIndex: null, modelIndex: 0 },
        sourceModel: 'gpt-5.2-codex',
        alias: 'codex-high',
        effort: 'high' as string | null,
        provider: 'Codex OAuth',
        kind: 'codex-oauth',
        oauthChannel: 'codex' as string | null,
      },
    ],
    speedAliases: [
      {
        position: { section: 'oauth-model-alias', providerIndex: null, modelIndex: 0 },
        sourceModel: 'gpt-5.2-codex',
        alias: 'codex-fast',
        serviceTier: 'priority',
        provider: 'Codex OAuth',
        kind: 'codex-oauth',
        oauthChannel: 'codex' as string | null,
      },
    ],
    aliasSources: [
      { id: 'codex:gpt-5.2-codex', model: 'gpt-5.2-codex', displayName: 'GPT-5.2 Codex', provider: 'Codex OAuth', kind: 'codex-oauth', protocol: 'openai', reasoningLevels: ['low', 'medium', 'high', 'xhigh'] },
      { id: 'claude:claude-sonnet-4-6', model: 'claude-sonnet-4-6', displayName: 'Claude Sonnet 4.6', provider: 'Claude OAuth', kind: 'claude-oauth', protocol: 'anthropic', reasoningLevels: ['low', 'medium', 'high'] },
    ],
    codexSubagents: { enabled: true, maxConcurrentThreadsPerSession: 4, defaultSubagentModel: null, defaultSubagentReasoningEffort: 'medium', interruptMessage: true },
    codexCatalog: {
      defaultAutoReviewModel: null as string | null,
      revision: 'mock-catalog-r1',
      defaultOrder: ['gpt-5.2-codex', 'gpt-5.1-codex'],
      models: ['gpt-5.2-codex', 'gpt-5.1-codex', 'gpt-5.1-codex-mini'].map((slug) => {
        const configuration = {
          display_name: slug === 'gpt-5.2-codex' ? 'GPT-5.2 Codex' : slug === 'gpt-5.1-codex' ? 'GPT-5.1 Codex' : slug,
          description: 'Browser Mock model catalog',
          context_window: 272_000,
          max_context_window: 400_000,
          effective_context_window_percent: 90,
          auto_compact_token_limit: 244_800,
          default_reasoning_level: 'medium',
          supported_reasoning_levels: ['low', 'medium', 'high', 'xhigh'].map((effort) => ({ effort, description: `${effort} reasoning effort` })),
          input_modalities: ['text', 'image'],
          visibility: 'list',
          supports_parallel_tool_calls: true,
          supports_search_tool: true,
          base_instructions: 'You are Codex, a coding assistant.',
        };
        return {
          slug,
          hasOfficialTemplate: true,
          contextSource: 'template',
          customized: false,
          configuration,
          defaults: clone(configuration),
        };
      }),
    },
    harnessCatalog: {
      revision: 'mock-harness-r1',
      models: [
        { id: 'deepseek-chat', defaults: { name: 'DeepSeek Chat', input: ['text'], contextWindow: 64_000, maxTokens: 8_192 }, configuration: {} },
        { id: 'deepseek-reasoner', defaults: { name: 'DeepSeek Reasoner', input: ['text'], contextWindow: 64_000, maxTokens: 16_384 }, configuration: { reasoningEfforts: { high: 'high' } } },
      ],
      provider: { api: 'openai-completions', defaultContextWindow: 64_000 },
      baseUrl: 'http://127.0.0.1:8317/v1',
      defaultModel: 'deepseek-chat',
      configured: true,
    },
    codexSessionContexts: {} as Record<string, MockCodexSessionContext>,
    codexSessions: [
      { id: 'mock-session-1', title: 'Implement Browser Mock', cwd: 'E:\\projects\\mock-demo', modelProvider: 'cpa-gui', archived: false, updatedAtMs: Date.now() - 20 * 60_000, databasePath: 'C:\\Users\\Mock\\.codex\\state.sqlite' },
      { id: 'mock-session-2', title: 'Learn TypeScript types', cwd: 'E:\\projects\\typescript-study', modelProvider: 'openai', archived: false, updatedAtMs: Date.now() - 3 * 60 * 60_000, databasePath: 'C:\\Users\\Mock\\.codex\\state.sqlite' },
      { id: 'mock-session-3', title: 'Review legacy UI', cwd: 'E:\\projects\\legacy-ui', modelProvider: 'cpa-gui', archived: true, updatedAtMs: Date.now() - 3 * 24 * 60 * 60_000, databasePath: 'C:\\Users\\Mock\\.codex\\state.sqlite' },
    ],
  };
}

type MockCodexSessionMessage = {
  id: string;
  lineNumber: number;
  role: string;
  timestamp: string;
  content: string;
  rawType: string;
  model: string;
  callId: string | null;
};

type MockCodexSessionContext = {
  id: string;
  title: string;
  cwd: string;
  modelProvider: string;
  model: string;
  archived: boolean;
  updatedAtMs: number;
  rolloutPath: string;
  databasePath: string;
  messages: MockCodexSessionMessage[];
  stats: {
    totalLines: number;
    messageCount: number;
    userMessageCount: number;
    assistantMessageCount: number;
    toolCount: number;
    fileSizeBytes: number;
  };
  rawJsonlAvailable: boolean;
  rolloutSha256: string;
  rawJsonl: string;
};

function mockSessionRawJsonl(context: MockCodexSessionContext): string {
  const lines = [
    JSON.stringify({ type: 'session_meta', payload: { id: context.id, title: context.title, cwd: context.cwd, model_provider: context.modelProvider } }),
    JSON.stringify({ type: 'turn_context', payload: { model: context.model, cwd: context.cwd } }),
  ];
  for (const message of context.messages) {
    if (message.role === 'tool') {
      lines.push(JSON.stringify({
        type: 'response_item',
        payload: { type: 'function_call', name: 'exec_command', arguments: message.content, call_id: message.callId },
      }));
      continue;
    }
    lines.push(JSON.stringify({
      type: 'response_item',
      payload: {
        type: 'message',
        role: message.role,
        content: [{ type: message.role === 'assistant' ? 'output_text' : 'input_text', text: message.content }],
      },
    }));
  }
  return lines.join('\n') + '\n';
}

function mockSessionStats(context: MockCodexSessionContext) {
  const lines = context.rawJsonl.split('\n').filter((line) => line.trim().length > 0);
  return {
    totalLines: lines.length,
    messageCount: context.messages.filter((message) => message.role !== 'tool').length,
    userMessageCount: context.messages.filter((message) => message.role === 'user').length,
    assistantMessageCount: context.messages.filter((message) => message.role === 'assistant').length,
    toolCount: context.messages.filter((message) => message.role === 'tool').length,
    fileSizeBytes: new TextEncoder().encode(context.rawJsonl).length,
  };
}

function mockSessionContext(state: BrowserMockState, sessionId: string): MockCodexSessionContext {
  const cached = state.codexSessionContexts[sessionId];
  if (cached) return cached;
  const session = state.codexSessions.find((item) => item.id === sessionId);
  const context: MockCodexSessionContext = {
    id: sessionId,
    title: session?.title ?? 'Mock Session Title',
    cwd: session?.cwd ?? 'C:\\Workspace\\project',
    modelProvider: session?.modelProvider ?? 'cpa-gui',
    model: 'deepseek-v4.1',
    archived: session?.archived ?? false,
    updatedAtMs: session?.updatedAtMs ?? Date.now(),
    rolloutPath: `C:\\Users\\Mock\\.codex\\sessions\\rollout-${sessionId}.jsonl`,
    databasePath: session?.databasePath ?? 'C:\\Users\\Mock\\.codex\\state.sqlite',
    messages: [
      {
        id: 'msg-2',
        lineNumber: 2,
        role: 'user',
        timestamp: new Date(Date.now() - 3_600_000).toISOString(),
        content: 'Hello Codex, can you help me refactor the database module?',
        rawType: 'response_item',
        model: 'deepseek-v4.1',
        callId: null,
      },
      {
        id: 'msg-3',
        lineNumber: 3,
        role: 'assistant',
        timestamp: new Date(Date.now() - 3_500_000).toISOString(),
        content: 'Sure, I will inspect the current database schema and transactions first.',
        rawType: 'response_item',
        model: 'deepseek-v4.1',
        callId: null,
      },
      {
        id: 'tool-4',
        lineNumber: 4,
        role: 'tool',
        timestamp: new Date(Date.now() - 3_400_000).toISOString(),
        content: 'exec_command(cmd="Get-ChildItem -Directory")',
        rawType: 'response_item',
        model: 'deepseek-v4.1',
        callId: 'mock-call-1',
      },
    ],
    stats: {
      totalLines: 0,
      messageCount: 0,
      userMessageCount: 0,
      assistantMessageCount: 0,
      toolCount: 0,
      fileSizeBytes: 0,
    },
    rawJsonlAvailable: true,
    rolloutSha256: '0'.repeat(64),
    rawJsonl: '',
  };
  context.rawJsonl = mockSessionRawJsonl(context);
  context.stats = mockSessionStats(context);
  state.codexSessionContexts[sessionId] = context;
  return context;
}

function findAuthFile(state: BrowserMockState, name: string) {
  return state.authFiles.find((file) => file.name === name);
}

function mockModelDefinitions() {
  return {
    models: [
      { id: 'gpt-5.2-codex', display_name: 'GPT-5.2 Codex' },
      { id: 'claude-sonnet-4-6', display_name: 'Claude Sonnet 4.6' },
      { id: 'gemini-3-pro', display_name: 'Gemini 3 Pro' },
      { id: 'deepseek-chat', display_name: 'DeepSeek Chat' },
    ],
  };
}

function mockApiCall(state: BrowserMockState, body: JsonObject) {
  const quota = state.quotaApiCall(body);
  if (quota) return quota;
  const url = readString(body.url).toLowerCase();
  if (url.includes('/models')) {
    return {
      status_code: 200,
      body: {
        data: [
          { id: 'mock-large', display_name: 'Mock Large' },
          { id: 'mock-fast', display_name: 'Mock Fast' },
          { id: 'mock-reasoner', display_name: 'Mock Reasoner' },
        ],
      },
    };
  }
  if (!/\/(chat\/completions|responses|messages)(\?|$)/.test(url)) {
    throw new Error(`Browser Mock upstream request not implemented: ${readString(body.method)} ${readString(body.url)}`);
  }
  return {
    status_code: 200,
    body: {
      id: 'mock-response',
      choices: [{ message: { content: 'Browser Mock response' } }],
      content: [{ type: 'text', text: 'Browser Mock response' }],
    },
  };
}

function managementResponse(state: BrowserMockState, payload: JsonObject) {
  const request = asObject(payload.request);
  const method = readString(request.method).toUpperCase();
  const path = readString(request.path);
  const query = asObject(request.query);
  const body = request.body;

  const v8Provider = Object.entries(V8_PROVIDER_BY_SECTION).find(
    ([, provider]) => path === `/config/api-keys/${provider}`,
  );
  if (method === 'GET' && path === '/config') {
    return {
      ...clone(state.extendedConfig),
      'config-version': 8,
      'api-keys': Object.fromEntries(PROVIDER_SECTIONS.map((section) => [
        V8_PROVIDER_BY_SECTION[section],
        clone(state.providerConfig[section]),
      ])),
    };
  }
  if (method === 'GET' && path === '/config/api-keys') {
    return Object.fromEntries(PROVIDER_SECTIONS.map(section => [V8_PROVIDER_BY_SECTION[section], clone(state.providerConfig[section])]));
  }
  const legacySection = PROVIDER_SECTIONS.find(section => path === `/${section}`);
  if (method === 'GET' && legacySection) {
    return state.providerConfig[legacySection].flatMap(group => {
      const { keys, ...shared } = group;
      return legacySection === 'openai-compatibility'
        ? [{ ...clone(shared), 'api-key-entries': clone(keys) }]
        : asArray(keys).map(key => ({ ...clone(shared), ...clone(asObject(key)) }));
    });
  }
  if (v8Provider) {
    const section = v8Provider[0] as ProviderSection;
    if (method === 'GET') return clone(state.providerConfig[section]);
    if (method === 'PUT') {
      state.providerConfig[section] = asArray(body).map((item) => clone(asObject(item)));
      return { status: 'ok', 'config-version': 8 };
    }
  }
  if (method === 'GET' && path === '/credentials') {
    return { files: clone(state.authFiles).map(({ tags, ...file }) => file), observed_at: new Date().toISOString() };
  }
  if (method === 'GET' && path === '/credentials/download') {
    const file = findAuthFile(state, readString(query.name));
    if (!file) throw new Error(`Browser Mock credential not found: ${readString(query.name)}`);
    return clone(file);
  }
  if (method === 'GET' && path === '/credentials/models') return mockModelDefinitions();
  if (method === 'POST' && path === '/models/refresh') {
    return { ok: true, status: 'ok', changed_providers: [], catalog: [], codex_catalog: [], devin_catalog: [], sources: [], catalogs: [] };
  }
  if (method === 'GET' && path === '/config/routing') {
    const routing = asObject(state.extendedConfig.routing);
    const cooldown = asObject(routing.cooldown);
    return {
      strategy: state.coreConfig.routingStrategy,
      'session-affinity': state.coreConfig.routingSessionAffinity,
      'session-affinity-ttl': state.coreConfig.routingSessionAffinityTtl,
      retry: {
        'request-retry': state.coreConfig.requestRetry,
        'max-retry-credentials': state.coreConfig.maxRetryCredentials,
        'max-retry-interval': state.coreConfig.maxRetryInterval,
      },
      cooldown: {
        'disable-cooling': state.coreConfig.disableCooling,
        'transient-error-cooldown-seconds': typeof cooldown['transient-error-cooldown-seconds'] === 'number'
          ? cooldown['transient-error-cooldown-seconds']
          : -1,
      },
    };
  }
  if (method === 'PUT' && path.startsWith('/config/routing/')) {
    const subPath = path.slice('/config/routing/'.length);
    const routingMap: Record<string, string> = {
      strategy: 'routingStrategy',
      'session-affinity': 'routingSessionAffinity',
      'session-affinity-ttl': 'routingSessionAffinityTtl',
      'retry/request-retry': 'requestRetry',
      'retry/max-retry-credentials': 'maxRetryCredentials',
      'retry/max-retry-interval': 'maxRetryInterval',
      'cooldown/disable-cooling': 'disableCooling',
    };
    if (routingMap[subPath]) {
      updateCoreConfig(state, { settings: { [routingMap[subPath]]: body } });
    } else {
      state.extendedConfig = applyTemplateChanges(state.extendedConfig, [{
        path: ['routing', ...subPath.split('/')],
        value: body,
        remove: false,
        expected: null,
        expectedExists: false,
      }]);
    }
    return { status: 'ok', 'config-version': 8 };
  }
  if (method === 'GET' && path.startsWith('/routing/model-definitions/')) return mockModelDefinitions();
  if (method === 'GET' && path === '/config/oauth/excluded-models') {
    return clone(state.oauthExcludedModels);
  }
  if (method === 'PUT' && path === '/config/oauth/excluded-models') {
    state.oauthExcludedModels = clone(asObject(body)) as Record<string, string[]>;
    return { status: 'ok', 'config-version': 8 };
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
    const file = state.authFiles.find(file => file.auth_index === authIndex);
    if (!file) throw new Error(`Browser Mock credential not found: ${authIndex}`);
    const models = asArray(file.cooldowns).map(item => readString(asObject(item).model_key)).filter(Boolean);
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
  if (method === 'DELETE' && path === '/oauth/session') {
    state.oauthSessions.delete(readString(query.state));
    return null;
  }
  throw new Error(`Browser Mock management request not implemented: ${method} ${path}`);
}

const CORE_CONFIG_PATHS: Record<string, string> = {
  debug: 'observability.logs.debug', commercialMode: 'server.commercial-mode',
  loggingToFile: 'observability.logs.logging-to-file', logsMaxTotalSizeMb: 'observability.logs.logs-max-total-size-mb',
  errorLogsMaxFiles: 'observability.logs.error-logs-max-files', usageStatisticsEnabled: 'observability.usage.usage-statistics-enabled',
  redisUsageQueueRetentionSeconds: 'observability.usage.redis-usage-queue-retention-seconds',
  requestLog: 'observability.logs.request-log', pluginsEnabled: 'plugins.enabled',
  host: 'server.host', port: 'server.port', routingStrategy: 'routing.strategy', proxyUrl: 'requests.proxy-url',
  routingSessionAffinity: 'routing.session-affinity', routingSessionAffinityTtl: 'routing.session-affinity-ttl',
  disableCooling: 'routing.cooldown.disable-cooling', requestRetry: 'routing.retry.request-retry',
  maxRetryCredentials: 'routing.retry.max-retry-credentials', maxRetryInterval: 'routing.retry.max-retry-interval',
  streamingBootstrapRetries: 'requests.streaming.bootstrap-retries',
};

function updateCoreConfig(state: BrowserMockState, payload: JsonObject) {
  const settings = asObject(payload.settings);
  Object.assign(state.coreConfig, settings);
  const changes: TemplateConfigChange[] = Object.entries(settings).flatMap(([key, value]) => CORE_CONFIG_PATHS[key] ? [{ path: CORE_CONFIG_PATHS[key].split('.'), value, remove: false, expected: null, expectedExists: false }] : []);
  state.extendedConfig = applyTemplateChanges(state.extendedConfig, changes);
  state.guiSettings.host = state.coreConfig.host;
  state.guiSettings.port = state.coreConfig.port;
  const normalizedHost = state.coreConfig.host.trim().replace(/^\[|\]$/g, '').toLowerCase();
  state.coreConfig.allowLan = Boolean(normalizedHost) && !['127.0.0.1', 'localhost', '::1'].includes(normalizedHost);
  return clone(state.coreConfig);
}

function createActionResult(payload: JsonObject) {
  return {
    outcome: 'updated',
    enabled: true,
    model: readString(payload.model) || 'gpt-5.2-codex',
    changedFiles: ['C:\\Users\\Mock\\.config\\agent\\settings.json'],
    conflictFiles: [],
  };
}

const ERROR_SCENARIO_COMMANDS = new Set([
  'get_core_status',
  'get_gui_settings',
  'get_core_config_settings',
  'get_extended_core_config',
  'check_app_update',
  'check_app_version_display',
  'get_app_version_baselines',
  'check_latest_core',
  'management_request',
  'get_usage_overview',
  'get_core_models',
  'core_health_probe',
  'get_agent_config_statuses',
]);


const MOCK_AGENT_SOURCES = ['claude', 'codex', 'mcode', 'opencode', 'omp', 'pi', 'copilot', 'gemini', 'antigravity', 'kimi', 'workbuddy', 'codebuddy', 'dsh', 'grokbuild', 'zcode', 'stepcode'];

type MockAgentCounter = {
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  reasoningTokens: number;
  totalTokens: number;
  costUSD: number;
  samples: number;
};

const emptyMockCounter = (): MockAgentCounter => ({
  inputTokens: 0,
  outputTokens: 0,
  cacheReadTokens: 0,
  cacheCreationTokens: 0,
  reasoningTokens: 0,
  totalTokens: 0,
  costUSD: 0,
  samples: 0,
});

const addMockCounter = (target: MockAgentCounter, value: MockAgentCounter) => {
  target.inputTokens += value.inputTokens;
  target.outputTokens += value.outputTokens;
  target.cacheReadTokens += value.cacheReadTokens;
  target.cacheCreationTokens += value.cacheCreationTokens;
  target.reasoningTokens += value.reasoningTokens;
  target.totalTokens += value.totalTokens;
  target.costUSD += value.costUSD;
  target.samples += value.samples;
};

function mockAgentUsageReport(range: string, selected: string[], groupBy: string, granularity: string, cleared: boolean, customStart = '', customEnd = '') {
  const generatedAt = new Date().toISOString();
  const now = new Date();
  const pad = (value: number) => String(value).padStart(2, '0');
  const dayKey = (date: Date) => `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const historyDays = 120;
  const dayOffset = (value: string) => Math.round((today.getTime() - new Date(`${value}T00:00:00`).getTime()) / 86_400_000);
  const customEndOffset = /^\d{4}-\d{2}-\d{2}$/.test(customEnd) ? Math.max(0, dayOffset(customEnd)) : 0;
  const customSpan = /^\d{4}-\d{2}-\d{2}$/.test(customStart) ? Math.max(1, dayOffset(customStart) - customEndOffset + 1) : 1;
  const endOffset = range === 'custom' ? customEndOffset : 0;
  const span = range === 'today' ? 1 : range === '7d' ? 7 : range === '30d' ? 30 : range === 'custom' ? customSpan : historyDays;
  const hourAllowed = range !== 'all' && endOffset + span <= 30;
  const hourly = range === 'today' || (range === 'custom' && span === 1 && hourAllowed);
  const kind = granularity === 'hour' && hourAllowed ? 'hour'
    : granularity === 'hour' || granularity === 'day' ? 'day'
      : granularity === 'week' || granularity === 'month' ? granularity
        : hourly ? 'hour' : span > 92 ? 'week' : 'day';
  const end = new Date(today);
  end.setDate(end.getDate() - endOffset);
  const start = new Date(end);
  start.setDate(start.getDate() - (span - 1));
  const bucketOf = (date: Date, hour: number) => {
    if (kind === 'hour') return `${dayKey(date)}T${pad(hour)}`;
    if (kind === 'month') return dayKey(date).slice(0, 7);
    if (kind === 'week') {
      const monday = new Date(date);
      monday.setDate(monday.getDate() - ((monday.getDay() + 6) % 7));
      return dayKey(monday);
    }
    return dayKey(date);
  };
  const inWindow = (date: Date, hour: number) => {
    if (range === 'today') return dayKey(date) === dayKey(today) && hour <= now.getHours();
    return true;
  };
  const report = {
    schemaVersion: 2,
    generatedAt,
    lastSyncAt: cleared ? '' : generatedAt,
    syncing: false,
    bucket: kind,
    rangeStart: dayKey(start),
    rangeEnd: dayKey(end),
    totals: { ...emptyMockCounter(), days: 0 },
    previous: range === 'all' || cleared ? null : { totalTokens: 0, costUSD: 0 },
    sources: [] as Record<string, unknown>[],
    timeline: [] as Record<string, unknown>[],
    calendar: [] as { date: string; totalTokens: number; costUSD: number }[],
    hourly: [] as { weekday: number; hour: number; totalTokens: number; samples: number }[],
  };
  const timeline = new Map<string, MockAgentCounter>();
  for (let offset = 0; offset < span; offset += 1) {
    const date = new Date(start);
    date.setDate(date.getDate() + offset);
    for (let hour = 0; hour < 24; hour += 1) {
      if (inWindow(date, hour) && (kind === 'hour' ? true : hour === 0)) timeline.set(bucketOf(date, hour), emptyMockCounter());
      if (kind === 'hour' && dayKey(date) === dayKey(today) && hour >= now.getHours()) break;
    }
  }
  const finish = () => {
    report.timeline = [...timeline.entries()].sort(([left], [right]) => left.localeCompare(right)).map(([bucket, counter]) => ({ bucket, ...counter }));
    return report;
  };
  if (cleared) {
    report.sources = MOCK_AGENT_SOURCES.map((source) => ({ source, status: 'empty', archivedAt: '', error: '', totals: { ...emptyMockCounter(), days: 0 }, models: [], series: [] }));
    return finish();
  }

  const profiles = [
    { source: 'claude', models: ['claude-opus-4-1', 'claude-sonnet-4-5'], base: 260_000, rate: 0.0000062, status: 'ok', idle: [2, 9] },
    { source: 'codex', models: ['gpt-5.2-codex', 'gpt-5'], base: 150_000, rate: 0.0000042, status: 'ok', idle: [3, 4, 11] },
    { source: 'pi', models: ['deepseek-v4.1-flash'], base: 52_000, rate: 0, status: 'archived', idle: [0, 1, 5] },
    { source: 'stepcode', models: ['step-5'], base: 42_000, rate: 0, status: 'ok', idle: [1, 5] },
  ];
  const included = (source: string) => selected.length === 0 || selected.includes(source);
  const calendar = new Map<string, MockAgentCounter>();
  const activeDays = new Set<string>();
  const hourWeights = Array.from({ length: 24 }, (_, hour) => Math.max(0, Math.sin(((hour - 7) / 16) * Math.PI)));
  const weightSum = hourWeights.reduce((sum, value) => sum + value, 0);
  const sample = (profile: typeof profiles[number], offsetFromToday: number) => {
    const counter = emptyMockCounter();
    if (profile.idle.includes(offsetFromToday % 13)) return counter;
    const wave = 0.55 + 0.45 * Math.sin((offsetFromToday + profile.base % 7) / 2.4);
    counter.inputTokens = Math.round(profile.base * wave);
    counter.outputTokens = Math.round(counter.inputTokens * 0.22);
    counter.cacheReadTokens = Math.round(counter.inputTokens * 1.8);
    counter.cacheCreationTokens = Math.round(counter.inputTokens * 0.16);
    counter.reasoningTokens = Math.round(counter.outputTokens * 0.3);
    counter.totalTokens = counter.inputTokens + counter.outputTokens + counter.cacheReadTokens + counter.cacheCreationTokens;
    counter.costUSD = Number((counter.totalTokens * profile.rate).toFixed(4));
    counter.samples = Math.round(6 + wave * 18);
    return counter;
  };
  const scale = (counter: MockAgentCounter, factor: number): MockAgentCounter => ({
    inputTokens: Math.round(counter.inputTokens * factor),
    outputTokens: Math.round(counter.outputTokens * factor),
    cacheReadTokens: Math.round(counter.cacheReadTokens * factor),
    cacheCreationTokens: Math.round(counter.cacheCreationTokens * factor),
    reasoningTokens: Math.round(counter.reasoningTokens * factor),
    totalTokens: Math.round(counter.totalTokens * factor),
    costUSD: counter.costUSD * factor,
    samples: Math.round(counter.samples * factor),
  });
  const cells = new Map<string, { totalTokens: number; samples: number }>();

  profiles.forEach((profile) => {
    const totals = emptyMockCounter();
    const days = new Set<string>();
    const sourceBuckets = new Map<string, MockAgentCounter>();
    for (let offset = 0; offset < span; offset += 1) {
      const date = new Date(start);
      date.setDate(date.getDate() + offset);
      const fromToday = endOffset + span - 1 - offset;
      const daily = sample(profile, fromToday);
      if (!daily.totalTokens) continue;
      for (let hour = 0; hour < 24; hour += 1) {
        if (!hourWeights[hour] || !inWindow(date, hour)) continue;
        if (dayKey(date) === dayKey(today) && hour > now.getHours()) continue;
        const counter = scale(daily, hourWeights[hour] / weightSum);
        addMockCounter(totals, counter);
        days.add(dayKey(date));
        if (!included(profile.source)) continue;
        const bucket = bucketOf(date, hour);
        const sourceCounter = sourceBuckets.get(bucket) ?? emptyMockCounter();
        addMockCounter(sourceCounter, counter);
        sourceBuckets.set(bucket, sourceCounter);
        addMockCounter(timeline.get(bucket) ?? (timeline.set(bucket, emptyMockCounter()).get(bucket) as MockAgentCounter), counter);
        addMockCounter(report.totals, counter);
        activeDays.add(dayKey(date));
      }
    }
    for (let fromToday = 0; included(profile.source) && fromToday < historyDays; fromToday += 1) {
      const date = new Date(today);
      date.setDate(date.getDate() - fromToday);
      const daily = sample(profile, fromToday);
      if (!daily.totalTokens) continue;
      const dayCounter = calendar.get(dayKey(date)) ?? emptyMockCounter();
      addMockCounter(dayCounter, daily);
      calendar.set(dayKey(date), dayCounter);
      for (let hour = 0; fromToday < 30 && hour < 24; hour += 1) {
        if (!hourWeights[hour]) continue;
        const counter = scale(daily, hourWeights[hour] / weightSum);
        const key = `${(date.getDay() + 6) % 7}-${hour}`;
        const cell = cells.get(key) ?? { totalTokens: 0, samples: 0 };
        cell.totalTokens += counter.totalTokens;
        cell.samples += counter.samples;
        cells.set(key, cell);
      }
    }
    if (report.previous && included(profile.source)) {
      for (let offset = 0; offset < (range === 'today' ? 1 : span); offset += 1) {
        const previous = sample(profile, endOffset + span + offset);
        report.previous.totalTokens += range === 'today' ? Math.round(previous.totalTokens * 0.6) : previous.totalTokens;
        report.previous.costUSD += range === 'today' ? previous.costUSD * 0.6 : previous.costUSD;
      }
    }
    const shares = profile.models.map((_, index) => profile.models.length === 1 ? 1 : index === 0 ? 0.72 : 0.28);
    report.sources.push({
      source: profile.source,
      status: profile.status,
      archivedAt: profile.status === 'archived' ? new Date(today.getTime() - 86_400_000 * 21).toISOString() : '',
      error: '',
      totals: { ...totals, days: days.size },
      models: included(profile.source) && totals.totalTokens > 0 ? profile.models.map((model, index) => ({
        model,
        inputTokens: Math.round(totals.inputTokens * shares[index]),
        outputTokens: Math.round(totals.outputTokens * shares[index]),
        cacheCreationTokens: Math.round(totals.cacheCreationTokens * shares[index]),
        cacheReadTokens: Math.round(totals.cacheReadTokens * shares[index]),
        reasoningOutputTokens: Math.round(totals.reasoningTokens * shares[index]),
        totalTokens: Math.round(totals.totalTokens * shares[index]),
        costUSD: Number((totals.costUSD * shares[index]).toFixed(4)),
        priced: profile.rate > 0,
        prompt: profile.rate > 0 ? 3 : null,
        completion: profile.rate > 0 ? 15 : null,
        cacheRead: profile.rate > 0 ? 0.3 : null,
        cacheCreation: profile.rate > 0 ? 3.75 : null,
        days: days.size,
      })) : [],
      series: [...sourceBuckets.entries()].sort(([left], [right]) => left.localeCompare(right)).flatMap(([bucket, counter]) => (
        groupBy === 'model'
          ? profile.models.map((model, index) => ({ bucket: `${bucket}|${model}`, ...scale(counter, shares[index]) }))
          : [{ bucket, ...counter }]
      )),
    });
  });

  MOCK_AGENT_SOURCES.forEach((source) => {
    if (report.sources.some((entry) => entry.source === source)) return;
    report.sources.push({
      source,
      status: source === 'opencode' ? 'ok' : 'empty',
      archivedAt: '',
      error: '',
      totals: { ...emptyMockCounter(), days: 0 },
      models: [],
      series: [],
    });
  });

  report.calendar = [...calendar.entries()].sort(([left], [right]) => left.localeCompare(right)).map(([date, counter]) => ({
    date,
    totalTokens: counter.totalTokens,
    costUSD: counter.costUSD,
  }));
  report.hourly = [...cells.entries()].map(([key, cell]) => {
    const [weekday, hour] = key.split('-').map(Number);
    return { weekday, hour, totalTokens: cell.totalTokens, samples: cell.samples };
  });
  report.totals.days = activeDays.size;
  return finish();
}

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
  if (networkOptions?.host !== undefined) {
    updateCoreConfig(state, { settings: { host: networkOptions.host } });
  }
  const mockLanIpv4 = networkOptions && 'lanIp' in networkOptions
    ? networkOptions.lanIp
    : '192.168.100.100';
  const acp: AcpStatus = {
    executable: 'C:/Users/demo/AppData/Local/agy/bin/agy.exe', profile: 'C:/ECPA/acp/antigravity',
    authenticated: false, busy: false, operation: '', models: [], selectedModel: '', error: null, latestProbe: null, upstreamEnabled: false, upstreamUrl: null,
    accounts: [{ id: 'default', label: 'Default', email: null as string | null, saved: false }], activeAccount: 'default',
    poolSettings: clone(DEFAULT_ACP_POOL_SETTINGS),
    activeRequests: 0,
    liveSessions: 0,
    accountRuntime: {},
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
  const ensureMockRuntime = (id: string): AcpAccountRuntime => {
    acp.accountRuntime ??= {};
    if (!acp.accountRuntime[id]) {
      acp.accountRuntime[id] = { authState: 'unknown', modelCount: 0, activeRequests: 0, liveSessions: 0, operating: false, cooldowns: [] };
    }
    return acp.accountRuntime[id];
  };
  const markMockAccountReady = (id: string) => {
    const rt = ensureMockRuntime(id);
    rt.authState = 'ready';
    rt.modelCount = mockAcpModels.length;
    rt.lastVerifiedAt = Math.floor(Date.now() / 1000);
    rt.lastError = null;
    rt.cooldowns = [];
  };
  const validateMockProxy = (value: unknown): string | null => {
    const raw = readString(value).trim();
    if (!raw) return null;
    if (raw.length > 512 || /[\u0000-\u001f\u007f\s]/u.test(raw)) {
      throw new Error("Enter a valid proxy URL (http://, https://, socks5://, socks5h://) or 'direct'");
    }
    if (raw.toLowerCase() === 'direct') return 'direct';
    const lower = raw.toLowerCase();
    if (!['http://', 'https://', 'socks5://', 'socks5h://', 'socks4://'].some(prefix => lower.startsWith(prefix) && raw.length > prefix.length)) {
      throw new Error("Enter a valid proxy URL (http://, https://, socks5://, socks5h://) or 'direct'");
    }
    return raw;
  };
  const clearMockAcp = () => Object.assign(acp, { authenticated: false, models: [], selectedModel: '', latestProbe: null });
  const mockAcpOperation = async (operation: string, action: () => void) => {
    if (acp.busy) throw new Error('An ACP operation is already running');
    acp.busy = true; acp.operation = operation; acp.error = null; acpCancelled = false;
    try {
      await sleep(Math.max(delayMs, 250));
      if (acpCancelled) throw new Error('ACP request cancelled');
      action();
    } catch (cause) { acp.error = cause instanceof Error ? cause.message : String(cause); throw cause; }
    finally { acp.busy = false; acp.operation = ''; }
    return clone(acp);
  };
  const appBaselines = { stable: state.appUpdateInfo.currentVersion, preview: '20261103-1137', installedSeries: 'stable' as const };
  const applyMockUpdateChannel = (channel: string, update = state.appUpdateInfo) => {
    const normalized = channel.trim() || 'stable';
    update.updateChannel = normalized;
    if (normalized.startsWith('preview')) {
      const tag = normalized === 'preview' ? 'preview-20261104-1623' : normalized;
      update.currentVersion = appBaselines.preview;
      update.latestVersion = '0.3.0-preview.20261104-1623';
      update.latestSeriesVersion = '20261104-1623';
      update.updateAvailable = false;
      update.currentBuildAt = '2026-11-03T11:37:00Z';
      update.latestBuildAt = '2026-11-04T16:23:00Z';
      update.releaseUrl = `https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/${tag}`;
      update.downloadFileName = 'EasyCLIProxyAPI-v0.3.0-preview.20261104-1623-Windows-amd64.zip';
      update.downloadUrl = `https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/${tag}/${update.downloadFileName}`;
    } else {
      update.currentVersion = appBaselines.stable;
      update.latestVersion = '0.3.0';
      update.latestSeriesVersion = '0.3.0';
      update.updateAvailable = true;
      update.currentBuildAt = null;
      update.latestBuildAt = null;
      update.releaseUrl = 'https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest';
      update.downloadFileName = 'EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip';
      update.downloadUrl = `https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v0.3.0/${update.downloadFileName}`;
    }
  };
  if (typeof window !== 'undefined') {
    const params = new URLSearchParams(window.location.search);
    const mockChannel = params.get('mockChannel');
    if (mockChannel) applyMockUpdateChannel(mockChannel);
    const mockAutoUpdate = params.get('mockAutoUpdate');
    if (mockAutoUpdate === '0' || mockAutoUpdate === 'false') {
      state.appUpdateInfo.autoUpdateSupported = false;
      state.appUpdateInfo.unsupportedReason = 'This application is not a portable version that supports automatic upgrades. Manually download the first supported version';
    }
  }
  let usageViewPreferences: Record<string, string> = {};
  let agentUsageCleared = false;
  let privacyMode: boolean | null = null;
  let themeSelection: ThemeSelection | null = null;
  if (scenario === 'empty') {
    state.usageEvents = [];
    state.usagePrices = [];
    state.usageStorage.databaseSizeBytes = 0;
    state.usageStorage.totalRecords = 0;
    state.coreConfig.apiKeys = [];
  }
  const pluginMock = createPluginMock(state, pluginPages, onPluginWebview);
  const emit = (event: string, payload: unknown) => emitEvent(event, clone(payload));
  if (scenario === 'running' && delayMs === 0 && typeof window !== 'undefined') {
    let pulseSeq = 100;
    window.setInterval(() => {
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return;
      if (!state.coreStatus.ready || state.usageEvents.length < 3) return;
      const slot = pulseSeq % 3;
      pulseSeq += 1;
      const template = state.usageEvents[slot];
      const latency = 460 + (pulseSeq % 5) * 65;
      state.usageEvents[slot] = {
        ...template,
        id: `mock-live-${pulseSeq}`,
        row_id: `live-${pulseSeq}`,
        request_id: `mock-live-req-${pulseSeq}`,
        timestamp: new Date(Date.now() - latency).toISOString(),
        latency_ms: latency,
        failed: false,
        canceled: false,
        failure_status: 0,
        failure_body: '',
      };
      emit('usage-records-updated', {});
    }, 4200);
  }
  let configVersion = 1;
  const configDocument: ConfigDocument = {
    yaml: initialMockConfigYaml,
    etag: `"${'1'.padStart(64, '0')}"`,
    remarks: [],
    remarksUnavailable: false,
    source: 'managementApi',
  };
  let reverseProxyConfig = {
    enabled: false,
    listenHost: '0.0.0.0',
    listenPort: 443,
    targetPort: state.coreConfig.port,
    certPath: '',
    keyPath: '',
  };
  let reverseProxyRunning = false;
  const reverseProxyState = () => ({
    running: reverseProxyRunning,
    listening: reverseProxyRunning ? `${reverseProxyConfig.listenHost}:${reverseProxyConfig.listenPort}` : null,
    target: reverseProxyRunning ? `127.0.0.1:${reverseProxyConfig.targetPort || state.coreConfig.port}` : null,
    requestsTotal: reverseProxyRunning ? 18 : 0,
    error: null,
    hardening: {
      loopbackBind: state.coreConfig.host === '127.0.0.1',
      trustedProxies: reverseProxyRunning,
      restartRequired: false,
    },
    config: clone(reverseProxyConfig),
  });
  let mcpServers: Array<{
    id: string;
    name: string;
    transport: string;
    command: string | null;
    args: string[];
    env: Record<string, string>;
    url: string | null;
    headers: Record<string, string>;
    enabled: boolean;
    description: string | null;
  }> = scenario === 'empty' ? [] : [
    {
      id: 'mcp-filesystem',
      name: 'filesystem',
      transport: 'stdio',
      command: 'npx',
      args: ['-y', '@modelcontextprotocol/server-filesystem', './workspace'],
      env: {},
      url: null,
      headers: {},
      enabled: true,
      description: 'Browser Mock local workspace file access server',
    },
    {
      id: 'mcp-docs-http',
      name: 'docs-search',
      transport: 'http',
      command: null,
      args: [],
      env: {},
      url: 'http://127.0.0.1:8788/mcp',
      headers: {},
      enabled: false,
      description: 'Browser Mock HTTP documentation search endpoint',
    },
  ];
  const mockSkills = scenario === 'empty' ? [] : [
    {
      id: 'skill-code-review',
      name: 'code-review',
      description: 'Structured pull request and diff review checklist for coding agents.',
      path: 'C:\\Users\\Mock\\.agents\\skills\\code-review\\SKILL.md',
      root: 'C:\\Users\\Mock\\.agents\\skills',
      source: 'project',
      enabled: true,
      fileCount: 2,
      body: '---\nname: code-review\ndescription: Structured pull request and diff review checklist for coding agents.\n---\n\n# Code Review Skill\n\n- Check correctness, edge cases, and security boundaries.\n- Verify tests cover new behavior.\n',
    },
  ];

  const accountSwitchMock = createAccountSwitchMock();
  const rankingMock = createRankingMock(scenario);

  const invoke = async (command: string, rawPayload?: unknown): Promise<unknown> => {
    await sleep(delayMs);
    const payload = asObject(rawPayload);
    if (scenario === 'error' && ERROR_SCENARIO_COMMANDS.has(command)) {
      throw new Error(`Browser Mock error scenario: ${command}`);
    }

    const pluginResponse = pluginMock.handle(command, payload);
    if (pluginResponse.handled) return pluginResponse.value;

    const accountSwitchResponse = accountSwitchMock.handle(command, payload);
    if (accountSwitchResponse !== undefined) return accountSwitchResponse;

    switch (command) {
      case 'plugin:app|version': return '0.2.97-mock';
      case 'plugin:app|name': return 'EasyCLIProxyAPI Browser Mock';
      case 'plugin:app|tauri_version': return '2.x-mock';
      case 'plugin:app|identifier': return 'com.cpa.gui.browser-mock';
      case 'plugin:dialog|open': {
        const options = asObject(payload.options);
        if (options.directory) return 'C:\\Users\\Mock\\Projects\\demo';
        const filters = Array.isArray(options.filters) ? options.filters : [];
        const isZip = filters.some((filter) => {
          const extensions = asObject(filter).extensions;
          return Array.isArray(extensions) && extensions.includes('zip');
        });
        return isZip
          ? 'C:\\Users\\Mock\\Downloads\\mock-theme.zip'
          : 'C:\\Users\\Mock\\Certificates\\mock.pem';
      }
      case 'plugin:dialog|save': return 'C:\\Users\\Mock\\Downloads\\mock-output.json';
      case 'save_usage_events_export': return null;
      case 'detect_core_platform': return { os: 'windows', arch: 'x86_64', assetOs: 'windows', assetArch: 'amd64', archiveKind: 'zip' };
      case 'get_linux_system_theme': return 'light';
      case 'detect_window_material': return null;
      case 'import_custom_theme': {
        const importPath = String(payload.path ?? '').trim();
        if (!importPath) throw new Error('not-found');
        if (!payload.overwrite) return { importedIds: [], existingIds: ['harbor-dark'] };
        return { importedIds: ['harbor-dark'], existingIds: [] };
      }
      case 'list_custom_themes': return { files: [
        { folder: 'harbor-dark', content: JSON.stringify(MOCK_CUSTOM_THEME) },
        { folder: 'harbor-image-dark', content: JSON.stringify({
          ...MOCK_CUSTOM_THEME, id: 'harbor-image-dark',
          name: { en: 'Harbor Image', 'zh-CN': '港湾·图片', 'zh-TW': '港灣·圖片', ja: 'ハーバー・画像' },
          assets: { backdropImage: 'assets/harbor.png' },
        }), backdropImage: 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=' },
      ], omitted: 0 };
      case 'set_app_locale':
      case 'open_external_url':
      case 'open_oauth_url':
      case 'resolve_windows_close_request':
      case 'open_auth_files_directory':
      case 'open_core_logs_directory':
      case 'open_custom_themes_directory':
      case 'set_window_material':
      case 'restart_agent_app':
      case 'restart_codex_app':
      case 'restart_opencode_app':
      case 'restart_codex_cli_daemon':
      case 'check_codex_oauth_login':
      case 'restore_codex_official_config':
      case 'create_agent_config_backup':
      case 'restore_agent_config_backup':
      case 'launch_agent': {
        const arguments_ = parseAgentLaunchArguments(String(payload.customArguments ?? ''));
        if (!arguments_) throw new Error('Invalid startup arguments');
        if (payload.target === 'app' && arguments_.length) throw new Error('Custom arguments require a CLI target');
        if (payload.client === 'deepseek-harness' && hasDeepSeekArgumentConflict(arguments_)) throw new Error('Use structured DeepSeek controls for these options');
        return null;
      }

      case 'get_cpa_connection': return { remoteActive: false, remoteSelected: false, endpoint: null, needsRepair: false, revision: 0 };
      case 'read_cpa_config_document':
      case 'save_cpa_config_document': {
        if (payload.revision !== 0) throw 'targetChanged';
        const localFallbackEtag = (version: number) => `"local-yaml-sha256:${version.toString(16).padStart(64, '0')}"`;
        const localFallbackDocument = (): ConfigDocument => ({
          ...clone(configDocument),
          etag: localFallbackEtag(configVersion),
          source: 'localYamlFallback',
          localFilePath: '/mock/cpa/config.yaml',
        });
        const isLocalFallbackSave = command === 'save_cpa_config_document'
          && typeof payload.etag === 'string'
          && payload.etag.startsWith('"local-yaml-sha256:');
        if (command === 'read_cpa_config_document') {
          if (scenario === 'error') return localFallbackDocument();
          if (!state.coreStatus.ready) throw 'startCore';
          return clone(configDocument);
        }
        if (isLocalFallbackSave) {
          if (!state.coreStatus.ready && scenario !== 'error') throw 'startCore';
          if (payload.etag !== localFallbackEtag(configVersion)) throw 'conflict';
          if (typeof payload.yaml !== 'string') throw 'rejected';
          if (payload.yaml !== configDocument.yaml) {
            configDocument.yaml = payload.yaml;
            configDocument.etag = `"${(++configVersion).toString(16).padStart(64, '0')}"`;
          }
          for (const { key, remark } of (payload.remarks ?? []) as KeyRemark[]) {
            configDocument.remarks = configDocument.remarks.filter(entry => entry.key !== key);
            if (remark) configDocument.remarks.push({ key, remark });
          }
          const recovered = scenario !== 'error';
          return {
            document: recovered ? clone(configDocument) : localFallbackDocument(),
            restartRequired: false,
            syncFailed: false,
            remarksFailed: false,
            readbackChanged: false,
          };
        }
        if (scenario === 'error') throw 'unavailable';
        if (!state.coreStatus.ready) throw 'startCore';
        if (payload.etag !== configDocument.etag) throw 'conflict';
        if (typeof payload.yaml !== 'string') throw 'rejected';
        if (payload.yaml !== configDocument.yaml) {
          configDocument.yaml = payload.yaml;
          configDocument.etag = `"${(++configVersion).toString(16).padStart(64, '0')}"`;
        }
        for (const { key, remark } of (payload.remarks ?? []) as KeyRemark[]) {
          configDocument.remarks = configDocument.remarks.filter(entry => entry.key !== key);
          if (remark) configDocument.remarks.push({ key, remark });
        }
        return { document: clone(configDocument), restartRequired: false, syncFailed: false, remarksFailed: false, readbackChanged: false };
      }
      case 'test_remote_cpa':
      case 'select_cpa_connection':
      case 'get_remote_cpa_keys':
      case 'save_remote_cpa_keys': throw 'notActive';
      case 'get_core_status': return clone(state.coreStatus);
      case 'main_window_active': return !document.hidden;
      case 'start_core_process': {
        if (!state.coreStatus.installed) throw new Error('Browser Mock: install the core first');
        Object.assign(state.coreStatus, { running: true, ready: true, managed: true, starting: false, processId: 42817, message: 'Browser Mock core is running' });
        state.guiSettings.runOnStartup = true;
        emit('core-status-changed', state.coreStatus);
        return clone(state.coreStatus);
      }
      case 'stop_core_process': {
        Object.assign(state.coreStatus, { running: false, ready: false, managed: false, starting: false, processId: null, message: 'Browser Mock core is stopped' });
        state.guiSettings.runOnStartup = false;
        emit('core-status-changed', state.coreStatus);
        return clone(state.coreStatus);
      }
      case 'restart_core_process': {
        if (!state.coreStatus.installed) throw new Error('Browser Mock: install the core first');
        Object.assign(state.coreStatus, { running: true, ready: true, managed: true, starting: false, processId: 42818, message: 'Browser Mock core restarted' });
        emit('core-status-changed', state.coreStatus);
        return clone(state.coreStatus);
      }
      case 'get_usage_view_preferences': return clone(usageViewPreferences);
      case 'get_agent_usage': {
        const query = asObject(payload.query);
        const range = typeof query.range === 'string' ? query.range : '7d';
        const sources = Array.isArray(query.sources) ? query.sources.filter((entry): entry is string => typeof entry === 'string') : [];
        const groupBy = query.groupBy === 'model' ? 'model' : 'source';
        const granularity = typeof query.granularity === 'string' ? query.granularity : '';
        const customStart = typeof query.start === 'string' ? query.start : '';
        const customEnd = typeof query.end === 'string' ? query.end : '';
        return mockAgentUsageReport(range, sources, groupBy, granularity, agentUsageCleared || !state.coreStatus.installed || scenario === 'empty', customStart, customEnd);
      }
      case 'sync_agent_usage': {
        if (scenario === 'error') throw new Error('Browser Mock: Agent usage sync failed');
        return {
          skipped: false,
          changedFiles: 3,
          scannedFiles: 835,
          durationMs: 118,
          lastSyncAt: new Date().toISOString(),
        };
      }
      case 'get_agent_usage_storage': {
        return {
          databaseSizeBytes: agentUsageCleared ? 0 : 4_718_592,
          dailyRows: agentUsageCleared ? 0 : 1_540,
          hourlyRows: agentUsageCleared ? 0 : 8_640,
          fileRows: agentUsageCleared ? 0 : 835,
          lastSyncAt: agentUsageCleared ? '' : new Date().toISOString(),
        };
      }
      case 'clear_agent_usage_history': {
        agentUsageCleared = true;
        return null;
      }
      case 'save_usage_view_preferences': {
        const values = asObject(payload.values);
        if (!payload.values || typeof payload.values !== 'object' || Array.isArray(payload.values) || Object.keys(values).length > 100
          || Object.entries(values).some(([key, value]) => typeof value !== 'string' || new TextEncoder().encode(key).length > 128 || new TextEncoder().encode(value as string).length > 16_384
            || (!key.startsWith('cpa-gui.usage-') && key !== 'cpa-gui.pricing-sync-source.v1'))) throw new Error('Invalid usage preferences');
        usageViewPreferences = clone(values) as Record<string, string>;
        return null;
      }
      case 'get_privacy_mode': return privacyMode;
      case 'save_privacy_mode': {
        if (typeof payload.enabled !== 'boolean') throw new Error('Invalid privacy mode');
        privacyMode = payload.enabled;
        return null;
      }
      case 'get_theme_selection': return clone(themeSelection);
      case 'save_theme_selection': {
        if (!isThemeSelection(payload.selection)
          || Object.keys(payload.selection).some(key => !['version', 'selectedId', 'lastLightId', 'lastDarkId'].includes(key))) throw new Error('Invalid theme selection');
        themeSelection = clone(payload.selection);
        return null;
      }
      case 'get_gui_settings': return clone(state.guiSettings);
      case 'get_core_config_settings': return clone(state.coreConfig);
      case 'get_extended_core_config': return clone(state.extendedConfig);
      case 'save_extended_core_config': {
        const changes = asArray(payload.changes) as TemplateConfigChange[];
        for (const change of changes) {
          const original = readTemplatePath(state.extendedConfig, change.path);
          if (original.exists !== change.expectedExists || (original.exists && !sameTemplateValue(original.value, change.expected))) throw new Error(`Configuration changed externally: ${change.path.join('.')}. Discard this group's changes and edit the latest values.`);
        }
        const before = state.extendedConfig;
        state.extendedConfig = applyTemplateChanges(before, changes);
        const syncValues: JsonObject = {};
        for (const [key, path] of Object.entries(CORE_CONFIG_PATHS)) {
          if (!changes.some((change) => change.path.join('.') === path)) continue;
          const current = readTemplatePath(state.extendedConfig, path.split('.'));
          if (current.exists) syncValues[key] = current.value;
          else if (key === 'requestLog' || key === 'pluginsEnabled') syncValues[key] = false;
        }
        Object.assign(state.coreConfig, syncValues);
        const restartRequired = changes.some((change) => !sameTemplateValue(readTemplatePath(before, change.path), readTemplatePath(state.extendedConfig, change.path)) && ['server.host', 'server.port', 'server.tls', 'server.trusted-proxies', 'server.discovery', 'management', 'oauth.auth-dir'].some((prefix) => change.path.join('.') === prefix || change.path.join('.').startsWith(`${prefix}.`)));
        emit('config-files-changed', { paths: ['cpa-core/config.yaml'], errors: [] });
        return { config: clone(state.extendedConfig), restartRequired };
      }
      case 'get_software_settings': return clone(state.softwareSettings);
      case 'get_core_tls_settings': return clone(state.tlsSettings);
      case 'get_core_sensitive_words_settings': return clone(state.sensitiveWords);
      case 'fetch_latest_sensitive_word_rules': return { rules: [
        { provider: 'antigravity', kind: 'replace', target: 'Codex', replacement: 'Cloud Assistant' },
        { provider: 'devin', kind: 'replace', target: 'Claude Code', replacement: 'Devin Assistant' },
        { provider: 'antigravity', kind: 'obfuscate', target: 'cloud-word', replacement: '' },
      ] };
      case 'save_core_sensitive_words_settings': {
        state.sensitiveWords = clone(asObject(payload.settings)) as typeof state.sensitiveWords;
        emit('config-files-changed', { paths: ['cpa-core/config.yaml'], errors: [] });
        return clone(state.sensitiveWords);
      }
      case 'save_software_settings': {
        Object.assign(state.softwareSettings, asObject(payload.settings));
        return clone(state.softwareSettings);
      }
      case 'save_core_tls_settings': {
        Object.assign(state.tlsSettings, asObject(payload.settings));
        state.extendedConfig = applyTemplateChanges(state.extendedConfig, [{ path: ['server', 'tls'], value: { enable: state.tlsSettings.enabled, cert: state.tlsSettings.cert, key: state.tlsSettings.key }, remove: false, expected: null, expectedExists: false }]);
        emit('config-files-changed', { paths: ['cpa-core/config.yaml'], errors: [] });
        return clone(state.tlsSettings);
      }
      case 'save_core_logging_settings':
      case 'save_network_endpoint_settings':
      case 'save_retry_settings':
      case 'save_session_routing_settings': {
        const config = updateCoreConfig(state, payload);
        emit('config-files-changed', { paths: ['cpa-core/config.yaml'], errors: [] });
        return config;
      }
      case 'set_core_routing_strategy': {
        const config = updateCoreConfig(state, { settings: { routingStrategy: readString(payload.strategy) } });
        emit('config-files-changed', { paths: ['cpa-core/config.yaml'], errors: [] });
        return config;
      }
      case 'set_core_proxy_url': {
        const proxyUrl = readString(payload.proxyUrl).trim();
        const proxyOverride = typeof payload.proxyOverride === 'boolean' ? payload.proxyOverride : Boolean(proxyUrl);
        const config = updateCoreConfig(state, { settings: { proxyUrl: proxyOverride ? proxyUrl : '', proxyOverride } });
        emit('config-files-changed', { paths: ['cpa-core/config.yaml'], errors: [] });
        return config;
      }
      case 'set_core_session_affinity': {
        return updateCoreConfig(state, { settings: { routingSessionAffinity: Boolean(payload.enabled) } });
      }
      case 'set_core_session_affinity_ttl': {
        return updateCoreConfig(state, { settings: { routingSessionAffinityTtl: readString(payload.ttl) } });
      }
      case 'add_core_api_key': {
        state.coreConfig.apiKeys.push({ apiKey: readString(payload.apiKey), remark: readString(payload.remark) });
        return clone(state.coreConfig);
      }
      case 'update_core_api_key': {
        const entry = state.coreConfig.apiKeys.find((item) => item.apiKey === payload.originalApiKey);
        if (entry) Object.assign(entry, { apiKey: readString(payload.apiKey), remark: readString(payload.remark) });
        return clone(state.coreConfig);
      }
      case 'delete_core_api_key': {
        state.coreConfig.apiKeys = state.coreConfig.apiKeys.filter((item) => item.apiKey !== payload.apiKey);
        return clone(state.coreConfig);
      }
      case 'get_core_management_secret_key': {
        return state.coreConfig.managementSecretConfigured ? state.managementSecretKey : null;
      }
      case 'set_core_management_secret_key': {
        const nextSecret = readString(payload.secretKey).trim();
        state.managementSecretKey = nextSecret;
        state.coreConfig.managementSecretConfigured = Boolean(nextSecret);
        state.coreConfig.managementSecretIsLegacyDefault = nextSecret === '123456';
        state.coreConfig.managementSecretReadable = Boolean(nextSecret);
        state.coreConfig.managementSecretMasked = nextSecret
          ? (nextSecret.length < 4 ? '••••••••' : `${nextSecret.slice(0, 2)}••••••${nextSecret.slice(-2)}`)
          : null;
        return clone(state.coreConfig);
      }
      case 'clear_core_management_secret_key': {
        state.managementSecretKey = '';
        state.coreConfig.managementSecretConfigured = false;
        state.coreConfig.managementSecretIsLegacyDefault = false;
        state.coreConfig.managementSecretReadable = false;
        state.coreConfig.managementSecretMasked = null;
        return clone(state.coreConfig);
      }

      case 'get_auto_update_status': return clone(state.autoUpdate);
      case 'set_auto_update_settings': {
        const settings = asObject(payload.settings) as AutoUpdateSettings;
        const invalid = validateAutoUpdateSettings(settings);
        if (invalid) throw new Error(invalid);
        if (state.autoUpdate.phase === 'installing') throw new Error('An update is being installed');
        state.autoUpdate.settings = clone(settings);
        state.autoUpdate.phase = settings.enabled ? 'waiting-update' : 'disabled';
        return clone(state.autoUpdate);
      }
      case 'retry_auto_update': {
        if (state.autoUpdate.phase === 'installing') throw new Error('An update is being installed');
        state.autoUpdate.error = null;
        state.autoUpdate.phase = 'waiting-update';
        return clone(state.autoUpdate);
      }
      case 'get_app_version_baselines': return clone(appBaselines);
      case 'check_app_version_display': {
        if (payload.series !== 'stable' && payload.series !== 'preview') throw new Error('Unsupported application version display series');
        const display = clone(state.appUpdateInfo);
        applyMockUpdateChannel(payload.series, display);
        if (payload.series === 'preview') display.skippedReleaseNotes = [];
        return display;
      }
      case 'check_app_update': return clone({
        ...state.appUpdateInfo,
        skippedReleaseNotes: state.appUpdateInfo.updateChannel === 'stable' && state.appUpdateInfo.updateAvailable
          ? state.appUpdateInfo.skippedReleaseNotes
          : [],
      });
      case 'refresh_managed_codex_model_catalog': return false;
      case 'get_app_update_task': return clone(state.appUpdateTask);
      case 'get_update_channel': return state.appUpdateInfo.updateChannel ?? 'stable';
      case 'list_update_channels': return ['stable', 'preview', 'preview-20261104-1623'];
      case 'set_update_channel': {
        const channel = String(payload.channel ?? 'stable');
        applyMockUpdateChannel(channel);
        return state.appUpdateInfo.updateChannel;
      }
      case 'start_app_update': {
        if (payload.preserveCore && !state.appUpdateInfo.preserveCoreSupported) throw new Error('Preserving the core is unsupported');
        Object.assign(state.appUpdateTask, {
          running: true,
          cancellable: true,
          phase: 'downloading',
          preserveCore: payload.preserveCore === true,
          targetVersion: typeof payload.expectedVersion === 'string' ? payload.expectedVersion : state.appUpdateInfo.latestVersion,
          downloadedBytes: 18 * 1024 * 1024,
          totalBytes: state.appUpdateInfo.downloadSizeBytes,
          percent: 38,
          message: 'Browser Mock is downloading an update',
        });
        emit('app-update-progress', state.appUpdateTask);
        return null;
      }
      case 'cancel_app_update': {
        Object.assign(state.appUpdateTask, { running: false, cancellable: false, phase: 'cancelled', message: 'Browser Mock update canceled' });
        emit('app-update-progress', state.appUpdateTask);
        return null;
      }
      case 'check_latest_core': return clone(state.coreLatest);
      case 'list_core_versions': return clone(state.coreVersions);
      case 'get_core_install_task': return clone(state.coreInstallTask);
      case 'install_core_version':
      case 'install_bundled_core': {
        const source = command === 'install_bundled_core' ? BUNDLED_CORE : state.coreLatest;
        const result = {
          version: command === 'install_bundled_core' ? source.version : readString(payload.version) || source.version,
          assetName: source.assetName,
          installDir: state.coreStatus.installDir,
          binaryPath: 'C:\\EasyCLIProxyAPI\\cpa-core\\cli-proxy-api.exe',
        };
        Object.assign(state.coreStatus, { installed: true, currentVersion: result.version, binaryPath: result.binaryPath, message: 'Browser Mock core installed' });
        Object.assign(state.coreInstallTask, { running: false, cancellable: false, phase: 'completed', downloaded: 64 * 1024 * 1024, total: 64 * 1024 * 1024, percent: 100, message: 'Browser Mock installation complete', result });
        emit('core-install-progress', state.coreInstallTask);
        emit('core-status-changed', state.coreStatus);
        return clone(result);
      }
      case 'cancel_core_install': return null;
      case 'detect_bundled_core': return clone(BUNDLED_CORE);
      case 'get_version_source_settings': return clone(state.versionSource);
      case 'set_download_source': {
        state.versionSource.source = readString(payload.source) || 'github';
        return clone(state.versionSource);
      }
      case 'add_custom_download_mirror': {
        const url = readString(payload.url);
        if (url && !state.versionSource.customMirrors.includes(url)) state.versionSource.customMirrors.push(url);
        return clone(state.versionSource);
      }
      case 'remove_custom_download_mirror': {
        state.versionSource.customMirrors = state.versionSource.customMirrors.filter((url) => url !== payload.url);
        if (state.versionSource.source === `custom:${payload.url}`) state.versionSource.source = 'github';
        return clone(state.versionSource);
      }
      case 'set_prefer_gitcode_downloads': return clone(state.versionSource);

      case 'management_request': return clone(managementResponse(state, payload));
      case 'import_vertex_credential': {
        const parsed: unknown = JSON.parse(new TextDecoder().decode(Uint8Array.from(asArray(payload.data) as number[])));
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('invalid json');
        const serviceAccount = asObject(parsed);
        const projectId = readString(serviceAccount.project_id).trim();
        const email = readString(serviceAccount.client_email).trim();
        if (!projectId || !readString(serviceAccount.private_key).trim()) {
          throw new Error('invalid service account');
        }
        const location = readString(payload.location).trim() || 'us-central1';
        const name = `vertex-${projectId.replace(/[\\/:]/g, '_').replace(/ /g, '-')}.json`;
        const existing = findAuthFile(state, name);
        const file = { name, provider: 'vertex', type: 'vertex', project_id: projectId, email, location,
          service_account: clone(serviceAccount), source: 'file',
          auth_index: existing?.auth_index ?? `mock-vertex-${crypto.randomUUID()}`, modtime: Date.now() };
        if (existing) state.authFiles[state.authFiles.indexOf(existing)] = file; else state.authFiles.push(file);
        return { status: 'ok', project_id: projectId, email, location, 'auth-file': name };
      }
      case 'upload_auth_file': {
        const name = readString(payload.name) || 'uploaded-mock.json';
        const parsed: unknown = JSON.parse(new TextDecoder().decode(Uint8Array.from(asArray(payload.data) as number[])));
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('Browser Mock: credential must be a JSON object');
        const content = asObject(parsed);
        const existing = findAuthFile(state, name);
        const file = { ...clone(content), name, provider: readString(content.provider || content.type) || 'codex', source: 'file',
          auth_index: existing?.auth_index ?? `mock-upload-${crypto.randomUUID()}`, modtime: Date.now() };
        if (existing) state.authFiles[state.authFiles.indexOf(existing)] = file; else state.authFiles.push(file);
        return { ok: true, name };
      }
      case 'resolve_api_access_remarks': {
        return asArray(payload.queries).map((query) => {
          const item = asObject(query);
          return readString(item.providerName) || 'Browser Mock Provider';
        });
      }
      case 'save_api_access_remark': return null;
      case 'provider_health_probe': return { firstTokenLatencyMs: 184, responseLatencyMs: 642 };
      case 'core_health_probe': {
        if (!state.coreStatus.ready) throw new Error('Browser Mock: the core is not ready');
        if (!readString(payload.model).trim()) throw new Error('Select a model first');
        return { firstTokenLatencyMs: 184, responseLatencyMs: 642 };
      }

      case 'get_acp_status': return clone(acp);
      case 'set_acp_upstream_enabled': {
        if (acp.busy) throw new Error('An ACP operation is already running');
        if (payload.enabled && !acp.authenticated) throw new Error('Connect ACP first');
        acp.upstreamEnabled = payload.enabled === true;
        acp.upstreamUrl = acp.upstreamEnabled ? 'http://127.0.0.1:18319/v1' : null;
        acp.latestProbe = null;
        return clone(acp);
      }
      case 'add_acp_account': {
        const label = validateAcpLabel(payload.label);
        if (!acp.executable) throw new Error('Install official Antigravity CLI before adding an account');
        if (acp.accounts.filter(a => a.saved).length >= 64) throw new Error('Up to 64 ACP accounts can be saved');
        return mockAcpOperation('login', () => {
          const id = (++acpSequence).toString(16).padStart(32, '0');
          acpAccountModels.set(acp.activeAccount, acp.selectedModel);
          acp.accounts = acp.accounts.filter(a => a.id !== 'default' || a.saved);
          acp.accounts.push({ id, label, email: 'work.acp@example.test', saved: true });
          acp.activeAccount = id;
          markMockAccountReady(id);
          Object.assign(acp, { authenticated: true, models: clone(mockAcpModels), selectedModel: mockAcpModels[0].id, latestProbe: null });
        });
      }
      case 'rename_acp_account': {
        const label = validateAcpLabel(payload.label);
        return mockAcpOperation('rename', () => {
          const account = acp.accounts.find(a => a.id === payload.accountId);
          if (!account) throw new Error('Unknown ACP account');
          account.label = label;
        });
      }
      case 'update_acp_account_settings': {
        const id = readString(payload.accountId);
        const patch = asObject(payload.patch);
        const account = acp.accounts.find(a => a.id === id);
        if (!account) throw new Error('Unknown ACP account');
        if (patch.label !== undefined) account.label = validateAcpLabel(patch.label);
        if (patch.enabled !== undefined) account.enabled = Boolean(patch.enabled);
        if (patch.priority !== undefined) {
          const priority = Math.max(0, Math.floor(readNumber(patch.priority, 0)));
          account.priority = priority;
        }
        if (patch.weight !== undefined) {
          const weight = Math.floor(readNumber(patch.weight, 1));
          if (weight < 1 || weight > 100) throw new Error('ACP account weight must be between 1 and 100');
          account.weight = weight;
        }
        if (patch.maxConcurrency !== undefined) {
          const limit = Math.floor(readNumber(patch.maxConcurrency, 1));
          if (limit < 1 || limit > 16) throw new Error('ACP account max concurrency must be between 1 and 16');
          account.maxConcurrency = limit;
        }
        if (patch.proxyUrl !== undefined) {
          account.proxyUrl = validateMockProxy(patch.proxyUrl);
        }
        return clone(acp);
      }
      case 'update_acp_pool_settings': {
        const next = asObject(payload.settings) as Partial<AcpPoolSettings>;
        const merged: AcpPoolSettings = { ...(acp.poolSettings || DEFAULT_ACP_POOL_SETTINGS), ...next };
        if (merged.maxGlobalConcurrency < 1 || merged.maxGlobalConcurrency > 128) throw new Error('ACP global max concurrency must be between 1 and 128');
        if (merged.maxLiveSessions < 4 || merged.maxLiveSessions > 256) throw new Error('ACP max live sessions must be between 4 and 256');
        if (merged.queueWaitMs < 0 || merged.queueWaitMs > 60000) throw new Error('ACP queue wait timeout must be between 0 and 60000 ms');
        if (merged.maxFailoverAttempts < 0 || merged.maxFailoverAttempts > 8) throw new Error('ACP failover attempts must be between 0 and 8');
        if (merged.cooldownBaseSecs < 5 || merged.cooldownBaseSecs > 3600) throw new Error('ACP cooldown base must be between 5 and 3600 seconds');
        if (merged.cooldownMaxSecs < merged.cooldownBaseSecs || merged.cooldownMaxSecs > 86400) throw new Error('ACP cooldown max must be between 10 and 86400 seconds');
        acp.poolSettings = merged;
        return clone(acp);
      }
      case 'verify_acp_account': {
        const id = readString(payload.accountId);
        const account = acp.accounts.find(a => a.id === id);
        if (!account) throw new Error('Unknown ACP account');
        if (!acp.executable) throw new Error('Install official Antigravity CLI before connecting');
        return mockAcpOperation('refresh', () => {
          account.saved = true;
          markMockAccountReady(id);
          if (acp.activeAccount === id) {
            Object.assign(acp, { authenticated: true, models: clone(mockAcpModels), selectedModel: acp.selectedModel || mockAcpModels[0].id });
          }
        });
      }
      case 'verify_all_acp_accounts': {
        if (!acp.executable) throw new Error('Install official Antigravity CLI before connecting');
        return mockAcpOperation('verify_all', () => {
          for (const account of acp.accounts) {
            if (account.enabled !== false && (account.saved || account.id === acp.activeAccount)) {
              markMockAccountReady(account.id);
              if (account.id === acp.activeAccount) {
                Object.assign(acp, { authenticated: true, models: clone(mockAcpModels), selectedModel: acp.selectedModel || mockAcpModels[0].id });
              }
            }
          }
        });
      }
      case 'reset_acp_account_cooldown': {
        const id = payload.accountId ? readString(payload.accountId) : null;
        acp.accountRuntime ??= {};
        for (const [key, rt] of Object.entries(acp.accountRuntime)) {
          if (!id || key === id) {
            rt.cooldowns = [];
            if (rt.authState === 'auth_required' || rt.authState === 'error') rt.authState = 'unknown';
            rt.lastError = null;
          }
        }
        return clone(acp);
      }
      case 'remove_acp_account': return mockAcpOperation('remove', () => {
        const id = readString(payload.accountId);
        if (!acp.accounts.some(a => a.id === id)) throw new Error('Unknown ACP account');
        acp.accounts = acp.accounts.filter(a => a.id !== id);
        acpAccountModels.delete(id);
        if (acp.accountRuntime) delete acp.accountRuntime[id];
        if (!acp.accounts.length) acp.accounts = [{ id: 'default', label: 'Default', email: null, saved: false }];
        if (acp.activeAccount === id) { acp.activeAccount = acp.accounts[0].id; clearMockAcp(); }
      });
      case 'logout_acp_account': return mockAcpOperation('logout', () => {
        const id = payload.accountId ? readString(payload.accountId) : acp.activeAccount;
        const account = acp.accounts.find(a => a.id === id);
        if (!account) throw new Error('Unknown ACP account');
        if (acp.accountRuntime) delete acp.accountRuntime[id];
        if (id === acp.activeAccount) clearMockAcp();
        account.email = null;
      });
      case 'switch_acp_account': {
        const id = readString(payload.accountId);
        if (!acp.accounts.some(account => account.id === id)) throw new Error('Unknown ACP account');
        return mockAcpOperation('refresh', () => {
          acpAccountModels.set(acp.activeAccount, acp.selectedModel);
          acp.activeAccount = id;
          markMockAccountReady(id);
          Object.assign(acp, { authenticated: true, models: clone(mockAcpModels), selectedModel: acpAccountModels.get(id) || mockAcpModels[0].id, latestProbe: null });
        });
      }
      case 'relogin_acp_account': return mockAcpOperation('login', () => {
        const id = payload.accountId ? readString(payload.accountId) : acp.activeAccount;
        const account = acp.accounts.find(a => a.id === id);
        if (!account) throw new Error('Unknown ACP account');
        account.saved = true;
        account.email = account.id === 'default' ? 'personal.acp@example.test' : 'work.acp@example.test';
        markMockAccountReady(account.id);
        if (id === acp.activeAccount) {
          Object.assign(acp, { authenticated: true, error: null, latestProbe: null, models: clone(mockAcpModels) });
          if (!acp.models.some(model => model.id === acp.selectedModel)) acp.selectedModel = acp.models[0].id;
        }
      });
      case 'acp_connect': return mockAcpOperation('login', () => {
        const account = acp.accounts.find(account => account.id === acp.activeAccount);
        if (account) { account.saved = true; account.email = account.id === 'default' ? 'personal.acp@example.test' : 'work.acp@example.test'; markMockAccountReady(account.id); }
        Object.assign(acp, { authenticated: true, error: null, latestProbe: null, models: clone(mockAcpModels) });
        if (!acp.models.some(model => model.id === acp.selectedModel)) acp.selectedModel = acp.models[0].id;
      });
      case 'select_acp_model': {
        if (acp.busy) throw new Error('Wait for the current ACP operation to finish');
        if (!acp.models.some(model => model.id === payload.model)) throw new Error('Refresh available ACP models first');
        acp.selectedModel = readString(payload.model);
        acp.latestProbe = null;
        return clone(acp);
      }
      case 'test_acp_connection': {
        if (acp.busy) throw new Error('An ACP operation is already running');
        const targetId = payload.accountId ? readString(payload.accountId) : acp.activeAccount;
        const targetModel = payload.model ? readString(payload.model) : acp.selectedModel;
        if (!acp.authenticated || !targetModel) throw new Error('Refresh available ACP models first');
        acp.busy = true; acp.operation = 'test'; acp.error = null; acp.latestProbe = null; acpCancelled = false;
        try {
          await sleep(Math.max(delayMs, 250));
          if (acpCancelled) throw new Error('ACP request cancelled');
          acp.latestProbe = { text: 'ACP_OK', model: targetModel, durationMs: 9214, firstTextMs: 8780, stopReason: 'end_turn', accountId: targetId };
          return clone(acp.latestProbe);
        } catch (cause) {
          acp.error = cause instanceof Error ? cause.message : String(cause);
          throw cause;
        } finally { acp.busy = false; acp.operation = ''; }
      }
      case 'cancel_acp_operation': acpCancelled = true; return null;
      case 'list_oauth_browsers': return [
        { id: 'default', label: 'System default browser' },
        { id: 'chrome', label: 'Google Chrome (Mock)' },
        { id: 'edge', label: 'Microsoft Edge (Mock)' },
      ];
      case 'start_oauth_login': {
        const provider = readString(payload.provider) || 'codex';
        const browser = readString(payload.browser);
        const session = `mock-oauth-${provider}-${Date.now()}`;
        state.oauthSessions.set(session, provider);
        return { url: `https://example.com/mock-oauth/${provider}?state=${session}`, state: session, opened: browser !== 'none', openError: null };
      }
      case 'get_oauth_status': {
        const session = readString(payload.state);
        const provider = state.oauthSessions.get(session);
        if (!provider) return { status: 'error', error: 'Unknown or canceled mock OAuth session' };
        if (provider && !state.authFiles.some((file) => file.name === `${provider}-mock-login.json`)) {
          // Like the core, a re-login can land in a new file for the same account
          // (Codex names files after the plan), next to the expired one.
          const expired = state.authFiles.find((file) => file.provider === provider && file.status === 'error');
          state.authFiles.push({
            name: `${provider}-mock-login.json`, provider, type: provider, source: 'file',
            auth_index: `mock-${provider}-${state.authFiles.length + 1}`, priority: 0, disabled: false, modtime: Date.now(),
            ...(expired ? { email: expired.email, account_id: expired.account_id, status: 'active' } : {}),
          });
        }
        return { status: 'ok', error: null };
      }
      case 'submit_oauth_callback': return null;

      case 'get_usage_collector_status': return {
        state: state.coreStatus.ready ? 'collecting' : 'waiting-core',
        message: state.coreStatus.ready ? 'Browser Mock is collecting usage records' : 'Waiting for the core to start',
        lastCollectedAt: new Date().toISOString(),
        totalRecords: state.usageEvents.length,
      };
      case 'get_usage_overview': return mockUsageOverview(filterMockUsage(state.usageEvents, asObject(payload.query) as UsageQuery), state.usagePrices, asObject(payload.query).speed_mode);
      case 'get_ranking_status': return rankingMock.getStatus();
      case 'get_ranking_leaderboard':
        return rankingMock.getLeaderboard(
          (readString(payload.board) || 'overall') as RankingBoard,
          (readString(payload.period) || 'today') as RankingPeriod,
        );
      case 'get_ranking_avatar':
        return rankingMock.getAvatar(readString(payload.avatarId), readString(payload.githubAvatarUrl));
      case 'get_ranking_preview':
        return rankingMock.getPreview(readString(payload.day) === 'yesterday' ? 'yesterday' : 'today');
      case 'update_ranking_settings':
        return rankingMock.updateSettings(
          typeof payload.reportingEnabled === 'boolean' ? payload.reportingEnabled : undefined,
          typeof payload.syncIntervalSeconds === 'number' ? payload.syncIntervalSeconds : undefined,
        );
      case 'start_ranking_registration': return rankingMock.startRegistration();
      case 'complete_ranking_registration': return rankingMock.completeRegistration();
      case 'cancel_ranking_pending_registration': return rankingMock.cancelPending();
      case 'sync_ranking_now': return rankingMock.syncNow();
      case 'withdraw_ranking': return rankingMock.withdraw();
      case 'reset_ranking_local': return rankingMock.resetLocal();
      case 'get_usage_analysis': {
        const analysis = mockUsageAnalysis(filterMockUsage(state.usageEvents, asObject(payload.query) as UsageQuery));
        if (scenario === 'empty') delete analysis.upstreams;
        return analysis;
      }
      case 'get_usage_events': {
        const query = asObject(payload.query);
        const page = Math.max(1, readNumber(query.page, 1));
        const pageSize = Math.max(1, readNumber(query.page_size, 50));
        const events = filterMockUsage(state.usageEvents, query as UsageQuery);
        const start = (page - 1) * pageSize;
        return {
          items: clone(events.slice(start, start + pageSize)),
          total: events.length,
          page,
          pageSize,
          totalPages: Math.max(1, Math.ceil(events.length / pageSize)),
        };
      }
      case 'get_usage_pricing': {
        return clone(mockUsagePricing(filterMockUsage(state.usageEvents, asObject(payload.query) as UsageQuery), state.usagePrices));
      }
      case 'get_usage_storage_settings': return clone(state.usageStorage);
      case 'save_usage_storage_settings': {
        state.usageStorage.maxDatabaseSizeMb = readNumber(payload.maxDatabaseSizeMb);
        state.usageStorage.deletedRecords = 0;
        return clone(state.usageStorage);
      }
      case 'shrink_usage_database': {
        const targetMb = readNumber(payload.targetDatabaseSizeMb, 64);
        state.usageStorage.databaseSizeBytes = targetMb * 1024 * 1024;
        state.usageStorage.deletedRecords = 42;
        state.usageStorage.totalRecords = Math.max(0, state.usageStorage.totalRecords - 42);
        return clone(state.usageStorage);
      }
      case 'repair_usage_cache_records': return { scanned: 312, repaired: 3, deleted: 1, backupPath: 'C:\\EasyCLIProxyAPI\\usage-records\\backups\\mock.sqlite' };
      case 'save_usage_model_price': {
        const next = asObject(payload.price ?? payload);
        const model = readString(next.model);
        const current = state.usagePrices.find((price) => price.model === model);
        const normalized = {
          model,
          prompt: readNumber(next.prompt),
          completion: readNumber(next.completion),
          cacheRead: readNumber(next.cacheRead),
          cacheCreation: readNumber(next.cacheCreation),
          promptConfigured: true,
          completionConfigured: true,
          cacheReadConfigured: true,
          cacheCreationConfigured: true,
          source: 'manual',
          sourceModelId: model,
          updatedAtMs: Date.now(),
        };
        if (current) Object.assign(current, normalized); else state.usagePrices.push(normalized);
        return null;
      }
      case 'delete_usage_model_price': {
        state.usagePrices = state.usagePrices.filter((price) => price.model !== payload.model);
        return null;
      }
      case 'preview_usage_model_prices': return {
        source: readString(payload.source) || 'models-dev',
        sourceUrl: 'https://example.com/browser-mock-prices.json',
        matches: clone(state.usagePrices),
        unmatched: ['mock-unknown-model'],
      };
      case 'apply_usage_model_prices': {
        const prices = asArray(payload.prices);
        for (const price of prices) await invoke('save_usage_model_price', { price });
        return { imported: prices.length };
      }

      case 'get_agent_environment_options': return { supported: false, defaultDirectory: '/home/user/.config', distributions: [] };
      case 'get_agent_config_statuses':
      case 'refresh_agent_config_statuses': return clone(state.agentStatuses);
      case 'get_core_models': {
        if (!state.coreStatus.ready) throw new Error('Browser Mock: the core is not ready');
        return invoke('get_agent_models', {});
      }
      case 'get_agent_models': return [
        { name: 'gpt-5.2-codex', alias: 'codex-latest', displayName: 'GPT-5.2 Codex', isAlias: true, contextWindow: 272_000, inputModalities: ['text', 'image'] },
        { name: 'claude-opus-4-6', displayName: 'Claude Opus 4.6', contextWindow: 200_000, inputModalities: ['text', 'image'] },
        { name: 'claude-sonnet-4-6', displayName: 'Claude Sonnet 4.6', contextWindow: 200_000, inputModalities: ['text', 'image'] },
        { name: 'claude-haiku-4-5', displayName: 'Claude Haiku 4.5', contextWindow: 200_000, inputModalities: ['text', 'image'] },
        { name: 'gemini-3-pro', displayName: 'Gemini 3 Pro', contextWindow: 1_000_000, inputModalities: ['text', 'image'] },
        { name: 'deepseek-chat', displayName: 'DeepSeek Chat', contextWindow: 64_000, inputModalities: ['text'] },
      ];
      case 'update_agent_config':
      case 'apply_agent_config_template':
      case 'install_pi_provider':
      case 'update_pi_provider':
      case 'repair_pi_provider':
      case 'set_agent_config_enabled':
      case 'close_codex_config_modification': return createActionResult(payload);
      case 'uninstall_pi_provider': return { ...createActionResult(payload), enabled: false, model: null };
      case 'check_pi_provider_update': return { installedVersion: '0.4.2', latestVersion: '0.4.3', updateAvailable: true };
      case 'clear_codex_config': return ['C:\\Users\\Mock\\.codex\\config.toml'];
      case 'preview_agent_config_template': return { revision: 'mock-template-r1', files: ['settings.json', 'models.json'] };
      case 'get_deepseek_harness_process_status': return clone(state.deepSeekStatus);
      case 'stop_deepseek_harness_process': {
        state.deepSeekStatus = { running: false, pid: null, mode: null };
        return clone(state.deepSeekStatus);
      }
      case 'restart_deepseek_harness_process': {
        state.deepSeekStatus = { running: true, pid: 43110, mode: 'web' };
        return clone(state.deepSeekStatus);
      }
      case 'list_agent_config_backups': return {
        versions: [{
          id: 'mock-backup-2026-09-25', createdAt: isoHoursAgo(5), fileCount: 2,
          location: 'C:\\EasyCLIProxyAPI\\agent-backups\\mock-backup-2026-09-25',
          files: [
            { path: 'settings.json', exists: true, size: 1_428 },
            { path: 'models.json', exists: true, size: 3_260 },
          ],
          restorable: true, error: null,
        }],
      };
      case 'preview_agent_config_backup': return {
        revision: 'mock-backup-r1',
        files: [{ path: 'settings.json', exists: true, size: 1_428 }],
        differences: [{ file: 'settings.json', field: 'model', before: 'gpt-5.1-codex', after: 'gpt-5.2-codex' }],
      };
      case 'delete_agent_config_backup': return null;

      case 'get_thinking_aliases': return clone(state.thinkingAliases);
      case 'get_speed_aliases': return clone(state.speedAliases);
      case 'get_model_alias_sources': return clone(state.aliasSources);
      case 'get_thinking_alias_sources': return clone(state.aliasSources);
      case 'get_speed_alias_sources': return clone(state.aliasSources);
      case 'get_model_alias_edit_source': {
        const alias = readString(payload.alias);
        const entry = state.thinkingAliases.find((item) => item.alias === alias);
        const source = state.aliasSources.find((item) => item.model === entry?.sourceModel) ?? state.aliasSources[0];
        return { source: clone(source), effort: entry?.effort ?? null, fast: state.speedAliases.some((item) => item.alias === alias && item.serviceTier === 'priority'), serviceTier: state.speedAliases.find((item) => item.alias === alias)?.serviceTier ?? null };
      }
      case 'create_thinking_alias': {
        const request = asObject(payload.request ?? payload);
        const entry = {
          position: { section: 'oauth-model-alias', providerIndex: null, modelIndex: state.thinkingAliases.length },
          sourceModel: readString(request.sourceModel ?? request.model),
          alias: readString(request.alias),
          effort: readString(request.effort) || null,
          provider: readString(request.provider) || 'Browser Mock',
          kind: readString(request.kind) || 'codex-oauth',
          oauthChannel: readString(request.oauthChannel) || null,
        };
        const originalAlias = readString(request.originalAlias) || entry.alias;
        const source = state.aliasSources.find((item) => item.id === request.sourceId);
        if (source) { entry.sourceModel = source.model; entry.provider = source.provider; entry.kind = source.kind; }
        state.speedAliases = state.speedAliases.filter((item) => item.alias !== originalAlias && item.alias !== entry.alias);
        const tier = readString(request.serviceTier) || (request.fast ? 'priority' : '');
        if (tier) state.speedAliases.push({ ...entry, serviceTier: tier });
        state.thinkingAliases = [...state.thinkingAliases.filter((item) => item.alias !== originalAlias && item.alias !== entry.alias), entry];
        return clone(state.thinkingAliases);
      }
      case 'delete_thinking_alias': {
        state.thinkingAliases = state.thinkingAliases.filter((item) => item.alias !== payload.alias);
        return clone(state.thinkingAliases);
      }
      case 'create_speed_alias': {
        const request = asObject(payload.request ?? payload);
        const entry = {
          position: { section: 'oauth-model-alias', providerIndex: null, modelIndex: state.speedAliases.length },
          sourceModel: readString(request.sourceModel ?? request.model),
          alias: readString(request.alias),
          serviceTier: readString(request.serviceTier) || 'priority',
          provider: readString(request.provider) || 'Browser Mock',
          kind: readString(request.kind) || 'codex-oauth',
          oauthChannel: readString(request.oauthChannel) || null,
        };
        state.speedAliases = [...state.speedAliases.filter((item) => item.alias !== entry.alias), entry];
        return clone(state.speedAliases);
      }
      case 'delete_speed_alias': {
        state.speedAliases = state.speedAliases.filter((item) => item.alias !== payload.alias);
        return clone(state.speedAliases);
      }

      case 'get_agent_system_prompt_editor': {
        const client = readString(payload.client) || 'zcode';
        const saved = claudePromptEditors.get(client);
        if (saved) return clone(saved);
        const supportsSwitch = client === 'claude-code' || client === 'claude-desktop';
        const defaultPrompt = `You are ${client}, a coding assistant.`;
        return {
          client,
          defaultPrompt,
          builtinDefaultPrompt: defaultPrompt,
          defaultSource: 'template',
          defaultCustomized: false,
          ...(supportsSwitch && { overridesEnabled: null }),
          defaultMode: 'replace',
          defaultPreserveDynamicContext: true,
          proxyActive: false,
          proxyPort: null,
          models: [
            { id: 'gpt-5.2-codex', customized: false, prompt: defaultPrompt, defaultPrompt, mode: 'replace', preserveDynamicContext: true },
            { id: 'claude-sonnet-4-6', customized: false, prompt: defaultPrompt, defaultPrompt, mode: 'replace', preserveDynamicContext: true },
          ],
        };
      }
      case 'save_agent_system_prompt_editor': {
        const req = asObject(payload.request);
        const client = readString(req.client) || 'zcode';
        const builtinDefaultPrompt = `You are ${client}, a coding assistant.`;
        const defaultCustomized = Boolean(req.defaultCustomized);
        const defaultPrompt = defaultCustomized ? readString(req.defaultPrompt) : builtinDefaultPrompt;
        const models = asArray(req.models).map(asObject).map((m) => ({
          id: readString(m.id),
          customized: Boolean(m.customized),
          prompt: Boolean(m.customized) ? readString(m.prompt) : defaultPrompt,
          defaultPrompt,
          mode: readString(m.mode) || 'replace',
          preserveDynamicContext: m.preserveDynamicContext !== false,
        }));
        const supportsSwitch = client === 'claude-code' || client === 'claude-desktop';
        const overridesEnabled = typeof req.overridesEnabled === 'boolean'
          ? req.overridesEnabled : claudePromptEditors.get(client)?.overridesEnabled ?? null;
        const anyActive = (!supportsSwitch || overridesEnabled !== false)
          && (defaultCustomized || models.some((m) => m.customized));
        const editor = {
          client,
          defaultPrompt,
          builtinDefaultPrompt,
          defaultSource: 'template',
          defaultCustomized,
          ...(supportsSwitch && { overridesEnabled }),
          defaultMode: readString(req.defaultMode) || 'replace',
          defaultPreserveDynamicContext: req.defaultPreserveDynamicContext !== false,
          proxyActive: anyActive,
          proxyPort: anyActive ? 18331 : null,
          models,
        };
        if (supportsSwitch) claudePromptEditors.set(client, editor);
        return clone(editor);
      }
      case 'get_codex_model_catalog_editor': return clone(state.codexCatalog);
      case 'get_codex_subagent_config': return clone(state.codexSubagents);
      case 'save_codex_subagent_config': {
        state.codexSubagents = { ...state.codexSubagents, ...asObject(payload.config) } as typeof state.codexSubagents;
        return { outcome: 'updated', enabled: true, model: null, changedFiles: ['~/.codex/config.toml'], conflictFiles: [] };
      }
      case 'save_codex_model_catalog_editor': {
        const request = asObject(payload.request);
        if (request.review_model !== undefined) state.codexCatalog.defaultAutoReviewModel = readString(asObject(request.review_model).model) || null;
        const models = asArray(request.models).map(asObject);
        state.codexCatalog.models = state.codexCatalog.models.map((model) => {
          const update = models.find((item) => item.slug === model.slug);
          return update ? { ...model, configuration: clone(asObject(update.configuration)) as typeof model.configuration, customized: true } : model;
        });
        const requestOrder = models.map((item) => String(item.slug));
        state.codexCatalog.models = requestOrder
          .map((slug) => state.codexCatalog.models.find((model) => model.slug === slug))
          .filter((model): model is NonNullable<typeof model> => Boolean(model))
          .concat(state.codexCatalog.models.filter((model) => !requestOrder.includes(model.slug)));
        state.codexCatalog.revision = `mock-catalog-${Date.now()}`;
        return { snapshot: clone(state.codexCatalog), synchronizationError: null };
      }
      case 'get_deepseek_harness_model_catalog_editor': return clone(state.harnessCatalog);
      case 'save_deepseek_harness_model_catalog_editor': {
        const request = asObject(payload.request);
        state.harnessCatalog = { ...state.harnessCatalog, ...clone(request), revision: `mock-harness-${Date.now()}`, configured: true } as typeof state.harnessCatalog;
        return clone(state.harnessCatalog);
      }

      case 'list_codex_sessions': {
        const request = asObject(payload.request);
        const offset = Math.max(0, readNumber(request.offset));
        const limit = Math.max(1, readNumber(request.limit, 50));
        return {
          codexHome: 'C:\\Users\\Mock\\.codex',
          databasePaths: ['C:\\Users\\Mock\\.codex\\state.sqlite'],
          sessions: clone(state.codexSessions.slice(offset, offset + limit)),
          totalCount: state.codexSessions.length,
          offset,
          limit,
          hasMore: offset + limit < state.codexSessions.length,
          warnings: [],
        };
      }
      case 'get_codex_session_context': {
        const request = asObject(payload.request);
        const sessionId = String(request.sessionId || 'mock-session-id');
        return clone(mockSessionContext(state, sessionId));
      }
      case 'open_codex_session_rollout': {
        const sessionId = String(asObject(payload.request).sessionId || '');
        if (!mockSessionContext(state, sessionId).rolloutPath) throw new Error('This session has no rollout file to open');
        return null;
      }
      case 'save_codex_session_context': {
        const request = asObject(payload.request);
        const sessionId = String(request.sessionId || '');
        const context = clone(mockSessionContext(state, sessionId));
        if (typeof request.title === 'string') context.title = request.title;
        if (typeof request.cwd === 'string') context.cwd = request.cwd;
        if (typeof request.model === 'string') context.model = request.model;
        if (typeof request.modelProvider === 'string') context.modelProvider = request.modelProvider;
        if (typeof request.archived === 'boolean') context.archived = request.archived;
        context.updatedAtMs = Date.now();

          for (const entry of asArray(request.messageUpdates)) {
            const update = asObject(entry);
            const index = context.messages.findIndex((message) => message.lineNumber === Number(update.lineNumber));
            if (index < 0) continue;
            if (update.deleted) {
              context.messages.splice(index, 1);
              continue;
            }
            if (typeof update.content === 'string') context.messages[index].content = update.content;
            if (typeof update.role === 'string') context.messages[index].role = update.role;
          }
          let nextLine = context.messages.reduce((max, message) => Math.max(max, message.lineNumber), 0) + 1;
          for (const entry of asArray(request.newMessages)) {
            const message = asObject(entry);
            context.messages.push({
              id: `mock-message-${nextLine}`,
              lineNumber: nextLine,
              role: String(message.role || 'user'),
              timestamp: new Date().toISOString(),
              content: String(message.content || ''),
              rawType: 'response_item',
              model: context.model,
              callId: null,
            });
            nextLine += 1;
          }
          context.messages.forEach((message, index) => {
            message.lineNumber = index + 2;
            message.id = `msg-${message.lineNumber}`;
          });
          context.rawJsonl = mockSessionRawJsonl(context);

        context.stats = mockSessionStats(context);
        state.codexSessionContexts[sessionId] = context;

        const target = state.codexSessions.find((item) => item.id === sessionId);
        if (target) {
          target.title = context.title;
          target.cwd = context.cwd;
          target.modelProvider = context.modelProvider;
          target.archived = context.archived;
          target.updatedAtMs = context.updatedAtMs;
        }

        return {
          success: true,
          sessionId,
          backupPath: `C:\\Users\\Mock\\.codex\\backups\\session-context-edits\\session-${sessionId}`,
          message: 'Session context updated in Mock',
        };
      }
      case 'delete_codex_sessions': {
        const request = asObject(payload.request);
        const ids = asArray(request.sessionIds).map(String);
        state.codexSessions = state.codexSessions.filter((session) => !ids.includes(session.id));
        return {
          results: ids.map((id) => ({ sessionId: id, status: 'deleted', message: 'Deleted by Browser Mock', backupPath: request.skipBackup ? null : 'C:\\Users\\Mock\\.codex\\backups\\mock.zip' })),
          deletedCount: ids.length,
          failedCount: 0,
        };
      }
      case 'set_codex_remote_compaction': {
        const codex = state.agentStatuses.find((status) => status.id === 'codex');
        if (codex) codex.codexRemoteCompaction = Boolean(payload.enabled);
        return {};
      }
      case 'set_codex_openai_provider': {
        const codex = state.agentStatuses.find((status) => status.id === 'codex');
        if (codex) codex.codexOpenaiProvider = Boolean(payload.enabled);
        return createActionResult(payload);
      }
      case 'repair_codex_session_metadata': {
        emit('codex-session-repair-progress', { phase: 'complete', percent: 100, processed: state.codexSessions.length, total: state.codexSessions.length });
        return {
          targetProvider: state.agentStatuses.find((status) => status.id === 'codex')?.codexOpenaiProvider ? 'openai' : 'cpa-gui', changedRolloutFiles: 2, sqliteRowsUpdated: 2,
          skippedLockedFiles: [], backupPath: 'C:\\Users\\Mock\\.codex\\backups\\repair.zip',
          encryptedContentWarning: null, warnings: [],
        };
      }
      case 'preview_codex_session_index_cleanup': return {
        snapshotSha256: 'mock-snapshot-sha256',
        candidates: [{ id: 'stale-thread-1', threadName: 'Missing session', updatedAt: isoHoursAgo(72) }],
      };
      case 'apply_codex_session_index_cleanup': return { prunedEntries: asArray(asObject(payload.request).threadIds).length, backupPath: 'C:\\Users\\Mock\\.codex\\backups\\index.json' };

      case 'get_codex_cli_daemon_running': return true;
      case 'get_lan_ipv4': return mockLanIpv4 ? [mockLanIpv4] : [];
      case 'reverse_proxy_get_state': return reverseProxyState();
      case 'reverse_proxy_apply':
      case 'reverse_proxy_start': {
        const next = asObject(payload.config);
        reverseProxyConfig = {
          enabled: command === 'reverse_proxy_start' ? true : Boolean(next.enabled),
          listenHost: readString(next.listenHost) || '0.0.0.0',
          listenPort: readNumber(next.listenPort, 443),
          targetPort: readNumber(next.targetPort, state.coreConfig.port),
          certPath: readString(next.certPath),
          keyPath: readString(next.keyPath),
        };
        reverseProxyRunning = reverseProxyConfig.enabled;
        if (reverseProxyRunning) {
          updateCoreConfig(state, { settings: { host: '127.0.0.1' } });
        }
        return reverseProxyState();
      }
      case 'reverse_proxy_stop': {
        reverseProxyConfig.enabled = false;
        reverseProxyRunning = false;
        return reverseProxyState();
      }
      case 'list_mcp_servers': return clone(mcpServers);
      case 'save_mcp_server': {
        const incoming = asObject(payload.server);
        const name = readString(incoming.name).trim();
        if (!name) throw new Error('Server name cannot be empty');
        const id = readString(incoming.id).trim() || `mcp-${name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'server'}`;
        const saved = {
          id,
          name,
          transport: readString(incoming.transport) || 'stdio',
          command: incoming.command == null ? null : readString(incoming.command),
          args: asArray(incoming.args).map(String),
          env: clone(asObject(incoming.env)) as Record<string, string>,
          url: incoming.url == null ? null : readString(incoming.url),
          headers: clone(asObject(incoming.headers)) as Record<string, string>,
          enabled: incoming.enabled !== false,
          description: incoming.description == null ? null : readString(incoming.description),
        };
        const existingIndex = mcpServers.findIndex(item => item.id === id);
        if (existingIndex >= 0) mcpServers[existingIndex] = saved;
        else mcpServers.push(saved);
        return clone(saved);
      }
      case 'delete_mcp_server': {
        mcpServers = mcpServers.filter(item => item.id !== readString(payload.id));
        return null;
      }
      case 'set_mcp_server_enabled': {
        const target = mcpServers.find(item => item.id === readString(payload.id));
        if (target) target.enabled = Boolean(payload.enabled);
        return null;
      }
      case 'sync_mcp_server_to_openclaw': return 'C:\\Users\\Mock\\.openclaw\\openclaw.json';
      case 'open_mcp_skills_directory': return null;
      case 'export_mcp_servers_json': {
        const map = Object.fromEntries(mcpServers.map(server => [
          server.name,
          {
            type: server.transport,
            ...(server.command ? { command: server.command } : {}),
            ...(server.args.length ? { args: server.args } : {}),
            ...(Object.keys(server.env).length ? { env: server.env } : {}),
            ...(server.url ? { url: server.url } : {}),
            ...(Object.keys(server.headers).length ? { headers: server.headers } : {}),
          },
        ]));
        return JSON.stringify({ mcpServers: map }, null, 2);
      }
      case 'import_mcp_servers_json': {
        const parsed = asObject(JSON.parse(readString(payload.raw) || '{}'));
        const map = asObject(parsed.mcpServers ?? parsed);
        let added = 0;
        let updated = 0;
        for (const [name, rawEntry] of Object.entries(map)) {
          const entry = asObject(rawEntry);
          const existing = mcpServers.find(item => item.name.toLowerCase() === name.toLowerCase());
          const transport = readString(entry.type || entry.transport) || (entry.url ? 'http' : 'stdio');
          const next = {
            id: existing?.id ?? `mcp-${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`,
            name,
            transport,
            command: entry.command ? readString(entry.command) : null,
            args: asArray(entry.args).map(String),
            env: clone(asObject(entry.env)) as Record<string, string>,
            url: entry.url ? readString(entry.url) : null,
            headers: clone(asObject(entry.headers)) as Record<string, string>,
            enabled: entry.enabled !== false,
            description: entry.description ? readString(entry.description) : null,
          };
          if (existing) {
            Object.assign(existing, next);
            updated += 1;
          } else {
            mcpServers.push(next);
            added += 1;
          }
        }
        return { added, updated, skipped: 0, errors: [] };
      }
      case 'list_skills': return mockSkills.map(({ body: _body, ...skill }) => clone(skill));
      case 'get_skill_detail': {
        const skill = mockSkills.find(item => item.path === readString(payload.path)) ?? mockSkills[0];
        if (!skill) throw new Error('Skill not found');
        return { entry: clone({ ...skill, body: undefined }), body: skill.body };
      }
      case 'set_skill_enabled': {
        const skill = mockSkills.find(item => item.path === readString(payload.path));
        if (skill) skill.enabled = Boolean(payload.enabled);
        return null;
      }
      case 'antigravity_bridge_get_status':
      case 'antigravity_bridge_save_settings':
      case 'antigravity_bridge_add_models':
      case 'antigravity_bridge_update_model':
      case 'antigravity_bridge_remove_model':
      case 'antigravity_bridge_download_electron':
      case 'antigravity_bridge_build_copy':
      case 'antigravity_bridge_remove_copy':
      case 'antigravity_bridge_launch_copy':
      case 'antigravity_bridge_merge_history_to_original': {
        const mockPort = state.guiSettings.port || 8317;
        const mockApiKeys = state.coreConfig.apiKeys.length
          ? state.coreConfig.apiKeys
          : [{ apiKey: '123456', remark: 'Default' }];
        const defaultConnections = [
          {
            id: 'mock-agy-cpa-1',
            source: 'cpa',
            model: 'claude-opus-4-6',
            displayName: null,
            baseUrl: `http://127.0.0.1:${mockPort}/v1`,
            hasApiKey: true,
            wireMode: 'auto',
            contextTokens: 512000,
            reasoningEfforts: ['low', 'medium', 'high', 'xhigh', 'max'],
            defaultReasoningEfforts: [],
            supportsImages: true,
            enabled: true,
          },
        ];
        const statusSnapshot = {
          platformSupported: true,
          supportedVersions: ['2.35.1', '2.35.2', '2.36.0'],
          bridgeRootDir: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge',
          bridgeConfigPath: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\bridge-config.json',
          diagnosticsDir: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\diagnostics',
          profileDir: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\profile',
          shareGeminiConfig: true,
          syncConversationHistory: Boolean(
            (payload.settings as { syncConversationHistory?: boolean } | undefined)
              ?.syncConversationHistory,
          ),
          originalRunning: false,
          localHistory: {
            copyConversationCount: 0,
            mergeableCount: 0,
            alreadyInOriginalCount: 0,
            fromBackup: false,
          },
          source: {
            path: 'C:\\Mock\\Programs\\antigravity',
            exists: true,
            version: '2.36.0',
            supportedVersion: true,
            hashVerified: true,
            message: null,
          },
          electron: {
            expectedVersion: '44.9.1',
            archiveName: 'electron-v44.9.1-win32-x64.zip',
            archivePath: 'C:\\Mock\\cache\\electron-v44.9.1-win32-x64.zip',
            checksumsPath: 'C:\\Mock\\cache\\electron-44.9.1-SHASUMS256.txt',
            archiveExists: true,
            checksumsExists: true,
            verified: true,
            sizeBytes: 118489088,
            error: null,
          },
          copy: {
            outputDir: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\dist\\Antigravity CPA',
            built: command === 'antigravity_bridge_build_copy' || command === 'antigravity_bridge_launch_copy',
            executablePath: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\dist\\Antigravity CPA\\Antigravity CPA.exe',
            running: command === 'antigravity_bridge_launch_copy',
            metadata:
              command === 'antigravity_bridge_build_copy' || command === 'antigravity_bridge_launch_copy'
                ? {
                    version: '2.36.0',
                    sourcePath: 'C:\\Mock\\Programs\\antigravity',
                    builtAt: new Date().toISOString(),
                    executablePath: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\dist\\Antigravity CPA\\Antigravity CPA.exe',
                    bridgeConfigPath: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\bridge-config.json',
                    loginIsolated: true,
                    contextCapLifted: true,
                    rendererPatched: true,
                  }
                : null,
          },
          cpa: {
            baseUrl: `http://127.0.0.1:${mockPort}/v1`,
            port: mockPort,
            selectedApiKey: mockApiKeys[0]?.apiKey || '123456',
            availableKeys: mockApiKeys.map((k: { apiKey: string; remark?: string }) => ({
              key: k.apiKey,
              masked: `${k.apiKey.slice(0, 3)}***`,
              remark: k.remark || 'Default',
            })),
          },
          connections: defaultConnections,
          diagnostics: {
            inventoryPath: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\diagnostics\\cloud-request-inventory.json',
            callsPath: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\diagnostics\\external-calls.jsonl',
            updatedAt: null,
            totalRequests: 0,
            externalRequests: 0,
            promptTokens: 0,
            cachedTokens: 0,
            cacheHitRate: 0,
            recentCalls: [],
            cataloguePreview: [
              {
                id: 'ecpa-ext-mockagycpa1',
                groupId: 'ecpa-ext-mockagycpa1',
                connectionId: 'mock-agy-cpa-1',
                displayName: 'claude-opus-4-6 · CPA',
                placeholderModel: 'MODEL_PLACEHOLDER_M1200',
                model: 'claude-opus-4-6',
                source: 'cpa',
                effort: null,
                contextTokens: 512000,
                maxTokens: 552000,
                maxOutputTokens: 32768,
                supportsImages: true,
                supportsThinking: false,
              },
            ],
          },
        };
        if (command === 'antigravity_bridge_merge_history_to_original') {
          return {
            mergedConversations: 0,
            skippedExisting: 0,
            copiedFiles: 0,
            status: statusSnapshot,
          };
        }
        return statusSnapshot;
      }
      case 'antigravity_bridge_discover_models':
        return [
          { id: 'claude-opus-4-6', contextTokens: 200000 },
          { id: 'gpt-5.4', reasoningEfforts: ['none', 'low', 'medium', 'high', 'xhigh'], contextTokens: 400000 },
          { id: 'gemini-2.5-pro', contextTokens: 1000000 },
        ];
      case 'antigravity_bridge_test_model':
        return {
          ok: true,
          mode: readString(payload.mode) === 'tools' ? 'tools' : 'chat',
          wireUsed: 'chat_completions',
          message: readString(payload.mode) === 'tools' ? 'Tool call and result roundtrip succeeded.' : 'OK',
          responsePreview: 'OK',
          latencyMs: 120,
        };
      case 'antigravity_bridge_open_directory':
        return null;
      case 'antigravity_bridge_get_diagnostics':
        return {
          inventoryPath: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\diagnostics\\cloud-request-inventory.json',
          callsPath: 'C:\\Mock\\EasyCLIProxyAPI\\antigravity-bridge\\diagnostics\\external-calls.jsonl',
          updatedAt: null,
          totalRequests: 0,
          externalRequests: 0,
          promptTokens: 0,
          cachedTokens: 0,
          cacheHitRate: 0,
          recentCalls: [],
          cataloguePreview: [],
        };
      case 'get_runtime_capabilities':
        return {
          mode: 'desktop',
          canOpenLocalBrowser: true,
          canOpenFileManager: true,
          canLaunchDesktopApps: true,
          canSelfUpdate: true,
          supportsNativePluginWebview: true,
          supportsNativeDialog: true,
          supportsTray: true,
          supportsAutostart: true,
          supportsWindowMaterial: true,
          appVersion: '0.0.0-mock',
          dataDir: '/mock/data',
        };
      case 'browse_server_path':
        return {
          currentPath: readString(payload.path) || '/mock/data',
          parentPath: '/mock',
          entries: [
            { name: 'certs', path: '/mock/data/certs', isDir: true, size: null },
            { name: 'config.yaml', path: '/mock/data/config.yaml', isDir: false, size: 1024 },
          ],
        };
      case 'resolve_plugin_entry_path':
        return `/v0/resource/plugins/${encodeURIComponent(readString(payload.pluginId) || 'demo')}/index.html`;
      case 'submit_acp_account_authorization':
        return null;
      case 'remote_core_settings':
        return null;
      case 'forget_cpa_instance':
        return {
          remoteActive: false,
          remoteSelected: false,
          endpoint: null,
          savedEndpoints: [],
          needsRepair: false,
          revision: 0,
        };
      default:
        if (command.startsWith('plugin:window|') || command.startsWith('plugin:webview|')) return null;
        console.warn(`[Browser Mock] Command not implemented: ${command}`, rawPayload);
        throw new Error(`Browser Mock command not implemented: ${command}`);
    }
  };

  return { scenario, invoke };
}
