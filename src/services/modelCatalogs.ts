import { remoteTargetRevision } from './remoteCpa';
import { invoke } from './platform';
import { getCurrentLocale, translate } from '../i18n';
import { isRecord, managementApi, readString } from './managementApi';

export type RefreshModelCatalogsResponse = {
  ok: true; status: 'ok';
  changed_providers?: string[] | null; catalog?: unknown[] | null; codex_catalog?: unknown[] | null;
  devin_catalog?: unknown[] | null; sources?: unknown[] | null; catalogs?: unknown[] | null;
};

export async function refreshModelCatalogs(): Promise<RefreshModelCatalogsResponse> {
  const external = remoteTargetRevision() !== undefined;
  let response: unknown;
  try {
    response = await managementApi.post('/models/refresh', undefined, { timeoutMs: 120_000 });
  } catch (error) {
    if (/Management API error \((404|405)\)/.test(error instanceof Error ? error.message : String(error))) {
      throw new Error(translate(getCurrentLocale(), 'home.catalog.unsupported'));
    }
    throw error;
  }
  if (!isRecord(response) || response.ok !== true || response.status !== 'ok'
    || (response.changed_providers != null
      && (!Array.isArray(response.changed_providers) || !response.changed_providers.every((p) => typeof p === 'string' && p.trim())))) {
    throw new Error(readString(response, 'error') || translate(getCurrentLocale(), 'home.catalog.invalidResponse'));
  }
  if (external) return response as RefreshModelCatalogsResponse;
  try {
    await invoke<boolean>('refresh_managed_codex_model_catalog');
  } catch (error) {
    throw new Error(translate(getCurrentLocale(), 'home.catalog.codexSyncFailed', {
      error: error instanceof Error ? error.message : String(error),
    }));
  }
  return response as RefreshModelCatalogsResponse;
}
