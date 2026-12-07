import { invoke } from './platform';
import { defaultProviderBaseUrl, normalizeBaseUrl, providerDefaultHeaders, type ModelOption, type ModelProvider } from './modelService';

export const PROVIDER_HEALTH_TIMEOUT_MS = 15_000;
export const PROVIDER_HEALTH_CONCURRENCY = 4;

export type ProviderHealthProbe = {
  url: string;
  header: Record<string, string>;
  data: string;
  protocol: 'openai-chat' | 'openai-responses' | 'claude' | 'gemini' | 'interactions';
  model: string;
  source: string;
  authIndex: string;
};

export type ProviderHealthProbeResult = {
  success: boolean;
  budgetExhausted?: boolean;
  firstTokenLatencyMs?: number;
  responseLatencyMs?: number;
  error?: string;
  timedOut?: boolean;
  errorCode?: 'missing-direct-key';
};

export type ProviderModelHealthResult = ProviderHealthProbeResult & {
  model: string;
  status: 'healthy' | 'failed' | 'budget-exhausted';
};

export type ProviderHealthCheckOptions = {
  provider: ModelProvider;
  baseUrl: string;
  apiKeys: string[];
  authIndex?: string;
  customHeaders?: Record<string, string>;
  timeoutMs?: number;
  proxyUrl?: string;
};

const headerValue = (headers: Record<string, string>, name: string) =>
  Object.entries(headers).find(([k]) => k.toLowerCase() === name.toLowerCase())?.[1] ?? '';

const setHeaderIfMissing = (headers: Record<string, string>, name: string, value: string) => {
  if (!Object.keys(headers).some((k) => k.toLowerCase() === name.toLowerCase())) headers[name] = value;
};

export const primaryProviderHealthCredential = (apiKeys: string[]): string =>
  apiKeys.map((k) => k.trim()).find(Boolean) ?? '';

export function mergeProviderHealthModels(discoveredModels: ModelOption[], configuredModels: ModelOption[]): ModelOption[] {
  const configured = new Map<string, ModelOption>();
  for (const model of configuredModels) {
    const name = model.name.trim();
    if (!name) continue;
    const key = name.toLowerCase();
    configured.set(key, { ...configured.get(key), ...model, name });
  }
  for (const model of discoveredModels) {
    const key = model.name.trim().toLowerCase();
    const selected = configured.get(key);
    if (selected) configured.set(key, { ...model, ...selected });
  }
  return Array.from(configured.values()).sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }));
}

export function buildProviderHealthProbe(
  provider: ModelProvider, baseUrl: string, model: string, apiKey: string, authIndex = '', customHeaders: Record<string, string> = {},
): ProviderHealthProbe {
  const normalizedBase = normalizeBaseUrl(baseUrl.trim() || defaultProviderBaseUrl(provider));
  const root = normalizedBase.replace(/\/(?:v1beta|v1)$/i, '');
  const headers = { ...customHeaders };
  const key = apiKey.trim();
  const google = provider === 'gemini' || provider === 'interactions' || provider === 'vertex';
  const normalizedModel = google ? model.trim().replace(/^models\//i, '') : model.trim();
  const meta = { model: normalizedModel, source: key, authIndex: authIndex.trim() };

  setHeaderIfMissing(headers, 'Content-Type', 'application/json');
  for (const [name, value] of Object.entries(providerDefaultHeaders(provider))) setHeaderIfMissing(headers, name, value);

  if (google) {
    if (key) setHeaderIfMissing(headers, 'x-goog-api-key', key);
    else if (authIndex) setHeaderIfMissing(headers, 'x-goog-api-key', '$TOKEN$');
    if (provider === 'interactions') {
      return { ...meta, url: `${root}/v1beta/interactions`, header: headers, protocol: 'interactions', data: JSON.stringify({ model: normalizedModel, input: 'hi', stream: true }) };
    }
    const url = provider === 'vertex'
      ? `${root}/v1/publishers/google/models/${encodeURIComponent(normalizedModel)}:streamGenerateContent?alt=sse`
      : `${root}/v1beta/models/${encodeURIComponent(normalizedModel)}:streamGenerateContent?alt=sse`;
    return { ...meta, url, header: headers, protocol: 'gemini', data: JSON.stringify({ contents: [{ parts: [{ text: 'hi' }] }], generationConfig: { maxOutputTokens: 16 } }) };
  }

  if (provider === 'claude') {
    const bearer = headerValue(headers, 'authorization').match(/^Bearer\s+(.+)$/i)?.[1]?.trim() ?? '';
    if (key) setHeaderIfMissing(headers, 'x-api-key', key);
    else if (bearer) setHeaderIfMissing(headers, 'x-api-key', bearer);
    else if (authIndex) setHeaderIfMissing(headers, 'x-api-key', '$TOKEN$');
    setHeaderIfMissing(headers, 'anthropic-version', '2023-06-01');
    return { ...meta, url: `${root}/v1/messages`, header: headers, protocol: 'claude', data: JSON.stringify({ model: normalizedModel, max_tokens: 16, stream: true, messages: [{ role: 'user', content: 'hi' }] }) };
  }

  if (key) setHeaderIfMissing(headers, 'Authorization', `Bearer ${key}`);
  else if (authIndex) setHeaderIfMissing(headers, 'Authorization', 'Bearer $TOKEN$');

  if (provider === 'codex' || provider === 'deepseek' || provider === 'xai' || provider === 'meta') {
    return {
      ...meta,
      url: provider === 'codex' ? `${root}/v1/responses` : `${normalizedBase}/responses`,
      header: headers,
      protocol: 'openai-responses',
      data: JSON.stringify({ model: normalizedModel, input: 'hi', stream: true }),
    };
  }

  const chatBase = normalizeBaseUrl(baseUrl);
  return {
    ...meta,
    url: chatBase ? `${chatBase}/chat/completions` : '',
    header: headers,
    protocol: 'openai-chat',
    data: JSON.stringify({ model: normalizedModel, messages: [{ role: 'user', content: 'hi' }], stream: true }),
  };
}

export async function checkProviderHealthProbe(
  provider: ModelProvider, baseUrl: string, model: string, apiKey: string, authIndex = '',
  customHeaders: Record<string, string> = {}, timeoutMs = PROVIDER_HEALTH_TIMEOUT_MS, proxyUrl?: string,
): Promise<ProviderHealthProbeResult> {
  try {
    const probe = buildProviderHealthProbe(provider, baseUrl, model, apiKey, authIndex, customHeaders);
    if (Object.values(probe.header).some((v) => v.includes('$TOKEN$'))) return { success: false, errorCode: 'missing-direct-key' };
    const res = await invoke<{ firstTokenLatencyMs?: number; responseLatencyMs: number; budgetExhausted?: boolean }>('provider_health_probe', {
      request: {
        ...(['interactions', 'vertex', 'xai', 'meta'].includes(provider) ? { sourceProvider: provider } : {}),
        protocol: probe.protocol, timeoutMs, data: probe.data, header: probe.header, url: probe.url,
        model: probe.model, source: probe.source, authIndex: probe.authIndex, proxyUrl: proxyUrl?.trim() || undefined,
      },
    });
    const firstTokenLatencyMs = Number.isFinite(res.firstTokenLatencyMs) ? Math.max(1, Math.round(res.firstTokenLatencyMs as number)) : undefined;
    const responseLatencyMs = Number.isFinite(res.responseLatencyMs) ? Math.max(1, Math.round(res.responseLatencyMs)) : firstTokenLatencyMs;
    return {
      success: !res.budgetExhausted,
      ...(res.budgetExhausted ? { budgetExhausted: true } : {}),
      ...(firstTokenLatencyMs === undefined ? {} : { firstTokenLatencyMs }),
      ...(responseLatencyMs === undefined ? {} : { responseLatencyMs }),
    };
  } catch (error) {
    const message = error instanceof Error ? error.message.trim() || error.name : String(error).replace(/^Error:\s*/i, '').trim();
    return { success: false, error: message, timedOut: /timed?\s*out|timeout|deadline has elapsed|超时/i.test(message) };
  }
}

export async function checkProviderModelHealth(options: ProviderHealthCheckOptions, model: string): Promise<ProviderModelHealthResult> {
  const result = await checkProviderHealthProbe(
    options.provider, options.baseUrl, model, primaryProviderHealthCredential(options.apiKeys),
    options.authIndex, options.customHeaders, options.timeoutMs, options.proxyUrl,
  );
  return { ...result, model, status: result.budgetExhausted ? 'budget-exhausted' : result.success ? 'healthy' : 'failed' };
}

export async function runProviderModelHealthChecks(
  models: ModelOption[],
  checkModel: (model: ModelOption, index: number) => Promise<ProviderModelHealthResult>,
  onModelChecked?: (result: ProviderModelHealthResult, index: number) => void,
  concurrency = PROVIDER_HEALTH_CONCURRENCY,
  signal?: AbortSignal,
): Promise<ProviderModelHealthResult[]> {
  const results: ProviderModelHealthResult[] = new Array(models.length);
  let nextIndex = 0;
  const workerCount = Math.min(models.length, Math.max(1, Math.floor(concurrency)));
  await Promise.all(Array.from({ length: workerCount }, async () => {
    while (nextIndex < models.length && !signal?.aborted) {
      const i = nextIndex++;
      const model = models[i];
      if (!model) continue;
      const result = await checkModel(model, i);
      if (signal?.aborted) break;
      results[i] = result;
      onModelChecked?.(result, i);
    }
  }));
  return results.filter((r) => r !== undefined);
}

export const checkProviderModelsHealth = (
  options: ProviderHealthCheckOptions, models: ModelOption[],
  onModelChecked?: (result: ProviderModelHealthResult, index: number) => void,
  concurrency = PROVIDER_HEALTH_CONCURRENCY, signal?: AbortSignal,
) => runProviderModelHealthChecks(models, (m) => checkProviderModelHealth(options, m.name), onModelChecked, concurrency, signal);
