import { remoteTargetRevision } from './remoteCpa';
import { invoke } from './platform';
import { getCurrentLocale, translate } from '../i18n';
import { isRecord, readString } from './managementApi';

export type VertexImportResult = { projectId: string; email: string; location: string; authFile: string };

export async function importVertexCredential(file: File, location: string): Promise<VertexImportResult> {
  const msg = (key: 'oauth.vertex.invalidFile' | 'oauth.vertex.invalidResponse') => translate(getCurrentLocale(), key);
  if (!file.name.toLowerCase().endsWith('.json')) throw new Error(msg('oauth.vertex.invalidFile'));
  const targetRevision = remoteTargetRevision();
  const bytes = new Uint8Array(await file.arrayBuffer());
  try { if (!isRecord(JSON.parse(new TextDecoder().decode(bytes)))) throw new Error(); }
  catch { throw new Error(msg('oauth.vertex.invalidFile')); }
  const response = await invoke<unknown>('import_vertex_credential', {
    targetRevision, name: file.name, data: Array.from(bytes), location: location.trim() || undefined,
  });
  if (!isRecord(response) || response.status !== 'ok') throw new Error(msg('oauth.vertex.invalidResponse'));
  return {
    projectId: readString(response, 'project_id'),
    email: readString(response, 'email'),
    location: readString(response, 'location'),
    authFile: readString(response, 'auth-file', 'auth_file'),
  };
}
