import { remoteTargetRevision } from './remoteCpa';
import { invoke } from './platform';
import { PROVIDER_HEALTH_CONCURRENCY, PROVIDER_HEALTH_TIMEOUT_MS, runProviderModelHealthChecks, type ProviderModelHealthResult } from './providerHealthCheck';

export type CoreHealthModel = { name: string; displayName?: string };
export type CoreModelHealthResult = ProviderModelHealthResult;

const roundLatency = (value: number | undefined) => (Number.isFinite(value) ? Math.max(1, Math.round(value as number)) : undefined);

export async function checkCoreModelHealth(model: string): Promise<CoreModelHealthResult> {
  try {
    const res = await invoke<{ firstTokenLatencyMs?: number; responseLatencyMs: number; budgetExhausted?: boolean }>(
      'core_health_probe',
      { targetRevision: remoteTargetRevision(), model, timeoutMs: PROVIDER_HEALTH_TIMEOUT_MS },
    );
    return {
      model,
      success: !res.budgetExhausted,
      status: res.budgetExhausted ? 'budget-exhausted' : 'healthy',
      ...(res.budgetExhausted ? { budgetExhausted: true } : {}),
      firstTokenLatencyMs: roundLatency(res.firstTokenLatencyMs),
      responseLatencyMs: roundLatency(res.responseLatencyMs),
    };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return {
      model, success: false, status: 'failed',
      error: message.replace(/^Error:\s*/i, '').trim(),
      timedOut: /timed?\s*out|timeout|deadline has elapsed|超时/i.test(message),
    };
  }
}

export function checkCoreModelsHealth(
  models: CoreHealthModel[], onModelChecked?: (result: CoreModelHealthResult) => void,
  signal?: AbortSignal, onModelStarted?: (model: CoreHealthModel) => void,
): Promise<CoreModelHealthResult[]> {
  const unique = Array.from(new Map(models.filter((m) => m.name.trim()).map((m) => [m.name, m])).values());
  return runProviderModelHealthChecks(
    unique,
    async (model) => { onModelStarted?.(model); return checkCoreModelHealth(model.name); },
    onModelChecked,
    PROVIDER_HEALTH_CONCURRENCY,
    signal,
  );
}
