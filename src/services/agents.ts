import { invoke as tauriInvoke } from './platform';
import { remoteTargetRevision } from './remoteCpa';
import { readAgentConfigDirectories } from './agentConfigDirectories';
import type { ClaudeDesktopModelMapping } from './claudeDesktopModels';
import type { ModelOption } from './modelService';
import type { DeepSeekHarnessLaunchOptions } from './deepSeekHarnessLaunch';

export type AgentClientId =
  | 'claude-code' | 'claude-desktop' | 'codex' | 'opencode' | 'openclaw' | 'hermes'
  | 'deepseek-harness' | 'zcode' | 'workbuddy' | 'stepcode' | 'antigravity-cli'
  | 'copilot-cli' | 'vscode-copilot' | 'kimi-code' | 'grok-build' | 'omp' | 'pi';

export type AgentExecutablePaths = Partial<Record<AgentClientId | `${AgentClientId}:app`, string>>;
export type AgentLaunchTarget = { id: 'app' | 'cli'; label: string; detail: string };
export type AgentModificationState = 'unconfigured' | 'applied' | 'invalid';
export type AgentConfigBackupFile = { path: string; exists: boolean | null; size: number | null };
export type AgentConfigBackupVersion = { id: string; createdAt: string | null; fileCount: number; location: string; files: AgentConfigBackupFile[]; restorable: boolean; error: string | null };
export type AgentConfigBackupListing = { versions: AgentConfigBackupVersion[] };
export type AgentConfigBackupPreview = { revision: string; files: AgentConfigBackupFile[]; differences: { file: string; field: string; before: string; after: string }[] };
export type DeepSeekHarnessProcessStatus = { running: boolean; pid: number | null; mode: string | null };
export type PiProviderUpdateStatus = { installedVersion: string | null; latestVersion: string | null; updateAvailable: boolean };
export type AgentConfigActionResult = { outcome: 'applied' | 'default' | 'updated' | 'unchanged'; enabled: boolean; model: string | null; changedFiles: string[]; conflictFiles: string[] };

export type ClaudeModelMappings = {
  responseLanguage?: string | null;
  desktopModels?: ClaudeDesktopModelMapping[];
  opus: string; sonnet: string; haiku: string; fable: string;
  fable1m: boolean; opus1m: boolean; sonnet1m: boolean; haiku1m: boolean;
  maxContextTokens: number; autoCompactPct: number; disableAutoCompact: boolean;
  manageDefaultModel: boolean; manageSubagentModel: boolean; startupModel: string; subagentModel: string;
};

export type AgentConfigStatus = {
  id: AgentClientId; name: string; supportedPlatform: boolean; installed: boolean; pluginInstalled: boolean;
  launchTargets: AgentLaunchTarget[]; version: string | null; cliVersion: string | null; appVersion: string | null;
  pluginVersion: string | null; configExists: boolean; configValid: boolean; configured: boolean;
  connectionState: 'configured' | 'not-configured' | 'needs-update' | 'invalid';
  configurationSynchronized: boolean; currentModel: string | null; currentApiKey?: string | null; currentBaseUrl?: string | null;
  oauthConfiguration: boolean; codexNativeOauth: boolean; codexOpenaiProvider?: boolean;
  codexRemoteCompaction?: boolean; modificationEnabled: boolean; modificationState: AgentModificationState;
  backupAvailable: boolean; appliedModel: string | null;
  claudeCodeModelMappings: ClaudeModelMappings | null; claudeDesktopModelMappings: ClaudeModelMappings | null;
  warnings: string[]; error: string | null;
};

export type CodexSubagentConfig = {
  enabled: boolean; maxConcurrentThreadsPerSession: number | null;
  defaultSubagentModel: string | null; defaultSubagentReasoningEffort: string | null; interruptMessage: boolean;
};

type AgentConfigPayload = {
  client: AgentClientId; model: string; oauthConfiguration: boolean;
  claudeCodeModelMappings: ClaudeModelMappings | null; claudeDesktopModelMappings: ClaudeModelMappings | null;
  apiKey?: string | null;
};

export const invokeAgentCommand = <Result>(command: string, args?: Record<string, unknown>): Promise<Result> =>
  tauriInvoke<Result>(command, { targetRevision: remoteTargetRevision(), configDirectories: readAgentConfigDirectories(), ...args });

const cmd = <Result>(command: string) => (): Promise<Result> => invokeAgentCommand<Result>(command);
const cmdWith = <Args extends Record<string, unknown>, Result>(command: string) =>
  (args: Args): Promise<Result> => invokeAgentCommand<Result>(command, args);

export const listAgentConfigBackups = cmdWith<{ client: string }, AgentConfigBackupListing>('list_agent_config_backups');
export const previewAgentConfigBackup = cmdWith<{ client: string; id: string }, AgentConfigBackupPreview>('preview_agent_config_backup');
export const restoreAgentConfigBackup = cmdWith<{ client: string; id: string; revision: string }, AgentConfigActionResult>('restore_agent_config_backup');
export const deleteAgentConfigBackup = cmdWith<{ client: string; id: string }, void>('delete_agent_config_backup');
export const createAgentConfigBackup = cmdWith<{ client: AgentClientId }, AgentConfigBackupVersion>('create_agent_config_backup');
export const refreshAgentConfigStatuses = cmdWith<{ executableOverrides: AgentExecutablePaths }, AgentConfigStatus[]>('refresh_agent_config_statuses');
export const getAgentConfigStatuses = cmdWith<{ executableOverrides: AgentExecutablePaths }, AgentConfigStatus[]>('get_agent_config_statuses');
export const getAgentModels = cmdWith<{ client: AgentClientId; apiKey?: string }, ModelOption[]>('get_agent_models');
export const getDeepSeekHarnessProcessStatus = cmd<DeepSeekHarnessProcessStatus>('get_deepseek_harness_process_status');
export const stopDeepSeekHarnessProcess = cmd<DeepSeekHarnessProcessStatus>('stop_deepseek_harness_process');
export const restartDeepSeekHarnessProcess = cmd<DeepSeekHarnessProcessStatus>('restart_deepseek_harness_process');
export const checkPiProviderUpdate = cmd<PiProviderUpdateStatus>('check_pi_provider_update');
export const restoreCodexOfficialConfig = cmd<AgentConfigActionResult>('restore_codex_official_config');
export const closeCodexConfigModification = cmd<AgentConfigActionResult>('close_codex_config_modification');
export const clearCodexConfig = cmd<string[]>('clear_codex_config');
export const getCodexSubagentConfig = cmd<CodexSubagentConfig>('get_codex_subagent_config');
export const saveCodexSubagentConfig = (config: CodexSubagentConfig) => invokeAgentCommand<AgentConfigActionResult>('save_codex_subagent_config', { config });
export const updateAgentConfig = cmdWith<AgentConfigPayload & { executableOverrides: AgentExecutablePaths }, AgentConfigActionResult>('update_agent_config');
export const applyAgentConfigTemplate = cmdWith<AgentConfigPayload & { revision: string }, AgentConfigActionResult>('apply_agent_config_template');
export const previewAgentConfigTemplate = cmdWith<AgentConfigPayload, { revision: string; files: string[] }>('preview_agent_config_template');
export const installPiProvider = cmdWith<{ model: string; executableOverrides: AgentExecutablePaths; apiKey?: string | null }, AgentConfigActionResult>('install_pi_provider');
export const updatePiProvider = cmdWith<{ model: string; executableOverrides: AgentExecutablePaths; apiKey?: string | null }, AgentConfigActionResult>('update_pi_provider');
export const repairPiProvider = cmdWith<{ model: string; apiKey?: string | null }, AgentConfigActionResult>('repair_pi_provider');
export const uninstallPiProvider = cmdWith<{ executableOverrides: AgentExecutablePaths }, AgentConfigActionResult>('uninstall_pi_provider');
export const setCodexOpenaiProvider = cmdWith<{ enabled: boolean }, AgentConfigActionResult>('set_codex_openai_provider');
export const setCodexRemoteCompaction = cmdWith<{ enabled: boolean }, void>('set_codex_remote_compaction');
export const setAgentConfigEnabled = cmdWith<{ client: Exclude<AgentClientId, 'codex'>; model: string; enabled: boolean; forceRestore: boolean; claudeCodeModelMappings: null; claudeDesktopModelMappings: null; executableOverrides: AgentExecutablePaths; apiKey?: string | null }, AgentConfigActionResult>('set_agent_config_enabled');
export const launchAgent = cmdWith<{ client: AgentClientId; target: 'app' | 'cli'; apiKey?: string | null; executablePath: string | null; desktopExecutablePath: string | null; workingDirectory: string | null; deepseekHarnessOptions: DeepSeekHarnessLaunchOptions | null; customArguments?: string | null }, void>('launch_agent');
export const restartAgentApp = cmdWith<{ client: AgentClientId; executablePath: string | null }, void>('restart_agent_app');
export const getCodexCliDaemonRunning = cmdWith<{ executablePath: string | null }, boolean>('get_codex_cli_daemon_running');
export const restartCodexCliDaemon = cmdWith<{ executablePath: string | null }, void>('restart_codex_cli_daemon');
