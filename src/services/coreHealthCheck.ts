import { remoteTargetRevision } from './remoteCpa';
import { invoke } from './platform';
import {
  cancelHealthProbes,
  createHealthProbeGroup,
  PROVIDER_HEALTH_CONCURRENCY,
  PROVIDER_HEALTH_TIMEOUT_MS,
  raceWithAbortAndTimeout,
  runProviderModelHealthChecks,
  type ProviderModelHealthResult,
} from './providerHealthCheck';

export type CoreHealthModel = { name: string; displayName?: string };
export type CoreModelHealthResult = ProviderModelHealthResult;

const roundLatency = (value: number | undefined) => (Number.isFinite(value) ? Math.max(1, Math.round(value as number)) : undefined);

export async function checkCoreModelHealth(
  model: string,
  signal?: AbortSignal,
  probeGroup?: string,
): Promise<CoreModelHealthResult> {
  try {
    const res = await raceWithAbortAndTimeout(
      invoke<{ firstTokenLatencyMs?: number; responseLatencyMs: number; budgetExhausted?: boolean }>(
        'core_health_probe',
        {
          targetRevision: remoteTargetRevision(),
          model,
          timeoutMs: PROVIDER_HEALTH_TIMEOUT_MS,
          ...(probeGroup ? { probeGroup } : {}),
        },
      ),
      PROVIDER_HEALTH_TIMEOUT_MS,
      signal,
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

export async function checkCoreModelsHealth(
  models: CoreHealthModel[], onModelChecked?: (result: CoreModelHealthResult) => void,
  signal?: AbortSignal, onModelStarted?: (model: CoreHealthModel) => void,
): Promise<CoreModelHealthResult[]> {
  const unique = Array.from(new Map(models.filter((m) => m.name.trim()).map((m) => [m.name, m])).values());
  const probeGroup = signal ? createHealthProbeGroup() : undefined;
  const onAbort = probeGroup ? () => cancelHealthProbes(probeGroup) : undefined;
  if (onAbort && signal) {
    if (signal.aborted) { onAbort(); return []; }
    signal.addEventListener('abort', onAbort, { once: true });
  }
  try {
    return await runProviderModelHealthChecks(
      unique,
      async (model) => { onModelStarted?.(model); return checkCoreModelHealth(model.name, signal, probeGroup); },
      onModelChecked,
      PROVIDER_HEALTH_CONCURRENCY,
      signal,
    );
  } finally {
    if (onAbort && signal) signal.removeEventListener('abort', onAbort);
  }
}
