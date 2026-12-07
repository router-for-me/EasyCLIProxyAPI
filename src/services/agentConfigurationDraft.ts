import type { ClaudeDesktopModelMapping } from './claudeDesktopModels';

export type AgentConfigurationClientId =
  | 'claude-code' | 'claude-desktop' | 'codex' | 'opencode' | 'openclaw' | 'hermes'
  | 'deepseek-harness' | 'zcode' | 'kimi-code' | 'grok-build' | 'omp' | 'pi';

export type AgentConfigurationModificationState = 'unconfigured' | 'applied' | 'invalid';
export type AgentConfigurationAction = 'apply' | 'update' | 'close';
export type ClaudeModelMappingClientId = 'claude-code' | 'claude-desktop';

export type AgentModelMappings = {
  responseLanguage?: string | null;
  desktopModels?: ClaudeDesktopModelMapping[];
  opus: string;
  sonnet: string;
  haiku: string;
  fable?: string;
  fable1m?: boolean;
  opus1m?: boolean;
  sonnet1m?: boolean;
  haiku1m?: boolean;
  maxContextTokens?: number;
  autoCompactPct?: number;
  disableAutoCompact?: boolean;
  manageDefaultModel?: boolean;
  manageSubagentModel?: boolean;
  startupModel?: string;
  subagentModel?: string;
};

type ResolveAgentConfigurationActionOptions = {
  client: AgentConfigurationClientId;
  modificationState: AgentConfigurationModificationState;
  configurationSynchronized?: boolean;
  selectedModel: string;
  appliedModel: string;
  oauthConfiguration: boolean;
  appliedOauthConfiguration: boolean;
  modelMappings: AgentModelMappings;
  appliedModelMappings: AgentModelMappings;
};

const SYNC_REQUIRED_CLIENTS = new Set<AgentConfigurationClientId>(['zcode', 'kimi-code', 'grok-build']);

export const sameAgentModel = (left: string, right: string) =>
  left.trim().toLocaleLowerCase() === right.trim().toLocaleLowerCase();

export const sameAgentModelMappings = (left: AgentModelMappings, right: AgentModelMappings) =>
  (left.desktopModels !== undefined || right.desktopModels !== undefined)
    ? left.desktopModels !== undefined && right.desktopModels !== undefined
      && left.desktopModels.length === right.desktopModels.length
      && left.desktopModels.every((entry, index) => {
        const other = right.desktopModels![index];
        return sameAgentModel(entry.model, other.model)
          && entry.alias.trim() === other.alias.trim()
          && Boolean(entry.context1m) === Boolean(other.context1m);
      })
    : sameAgentModel(left.opus, right.opus)
      && sameAgentModel(left.sonnet, right.sonnet)
      && sameAgentModel(left.haiku, right.haiku)
      && sameAgentModel(left.fable ?? left.sonnet, right.fable ?? right.sonnet)
      && Boolean(left.opus1m) === Boolean(right.opus1m)
      && Boolean(left.sonnet1m) === Boolean(right.sonnet1m)
      && Boolean(left.fable1m) === Boolean(right.fable1m)
      && Boolean(left.haiku1m) === Boolean(right.haiku1m)
      && (left.maxContextTokens ?? 200_000) === (right.maxContextTokens ?? 200_000)
      && (left.autoCompactPct ?? 90) === (right.autoCompactPct ?? 90)
      && Boolean(left.disableAutoCompact) === Boolean(right.disableAutoCompact)
      && (left.manageDefaultModel ?? true) === (right.manageDefaultModel ?? true)
      && (left.manageSubagentModel ?? true) === (right.manageSubagentModel ?? true)
      && (left.startupModel ?? '') === (right.startupModel ?? '')
      && (left.subagentModel ?? '') === (right.subagentModel ?? '')
      && (left.responseLanguage ?? null) === (right.responseLanguage ?? null);

export const resolveAgentModelMappingsDraftSource = <T>(
  current: T, applied: T | null | undefined, fallback: T, dirty: boolean,
): T => (dirty ? current : applied ?? fallback);

export const resolveAgentModelMappingsDraftSourceForClient = <T>(
  currentByClient: Record<ClaudeModelMappingClientId, T>,
  client: ClaudeModelMappingClientId,
  applied: T | null | undefined,
  fallback: T,
  dirty: boolean,
): T => resolveAgentModelMappingsDraftSource(currentByClient[client], applied, fallback, dirty);

export function resolveAgentConfigurationAction({
  client, modificationState, configurationSynchronized = true, selectedModel, appliedModel,
  oauthConfiguration, appliedOauthConfiguration, modelMappings, appliedModelMappings,
}: ResolveAgentConfigurationActionOptions): AgentConfigurationAction {
  if (modificationState !== 'applied') return 'apply';
  if (client === 'pi') return 'close';
  if (SYNC_REQUIRED_CLIENTS.has(client) && !configurationSynchronized) return 'update';
  const modelChanged = client === 'claude-code' || client === 'claude-desktop'
    ? !sameAgentModelMappings(modelMappings, appliedModelMappings)
    : Boolean(selectedModel.trim() && appliedModel.trim() && !sameAgentModel(selectedModel, appliedModel));
  const oauthChanged = client === 'codex' && oauthConfiguration !== appliedOauthConfiguration;
  return modelChanged || oauthChanged ? 'update' : 'close';
}
