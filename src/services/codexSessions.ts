import { invoke } from './platform';
import type {
  CodexHistoryStatus, CodexSessionContextDetail, CodexSessionDeleteBatchResult, CodexSessionPage, CodexSessionRepairResult,
  SaveCodexSessionContextRequest, SaveCodexSessionContextResult, SessionIndexCleanupPreview, SessionIndexCleanupResult,
} from './codexSessionState';

const cmd = <T, A>(name: string) => (args: A): Promise<T> => invoke<T>(name, args as Record<string, unknown>);

export const getCodexSessionContext = cmd<CodexSessionContextDetail, { request: { sessionId: string } }>('get_codex_session_context');
export const saveCodexSessionContext = cmd<SaveCodexSessionContextResult, { request: SaveCodexSessionContextRequest }>('save_codex_session_context');
export const openCodexSessionRollout = cmd<void, { request: { sessionId: string } }>('open_codex_session_rollout');
export const listCodexSessions = cmd<CodexSessionPage, { request: { offset: number; limit: number } }>('list_codex_sessions');
export const deleteCodexSessions = cmd<CodexSessionDeleteBatchResult, { request: { sessionIds: string[]; skipBackup?: boolean } }>('delete_codex_sessions');
export const getCodexHistoryStatus = (): Promise<CodexHistoryStatus> => invoke('get_codex_history_status');
export const repairCodexSessionMetadata = (args?: { expectedProvider: string }): Promise<CodexSessionRepairResult> => invoke('repair_codex_session_metadata', args);
export const previewCodexSessionIndexCleanup = (): Promise<SessionIndexCleanupPreview> => invoke('preview_codex_session_index_cleanup');
export const applyCodexSessionIndexCleanup = cmd<SessionIndexCleanupResult, { request: { snapshotSha256: string; threadIds: string[] } }>('apply_codex_session_index_cleanup');
