import { invoke } from './platform';

export type WireMode = 'auto' | 'chat_completions' | 'responses';
export type ConnectionSource = 'cpa' | 'custom';
export type ModelTestMode = 'chat' | 'tools';
export type BridgeDirectoryTarget = 'root' | 'copy' | 'diagnostics' | 'cache' | 'profile';

export type SourceInspection = {
  path: string; exists: boolean; version: string | null;
  minimumVersion: string; supportedVersion: boolean; canBuild: boolean; hashVerified: boolean; message: string | null;
};
export type ElectronCacheStatus = {
  expectedVersion: string; archiveName: string; archivePath: string; checksumsPath: string;
  archiveExists: boolean; localOverride: boolean; archiveNameMismatch: boolean; checksumsExists: boolean; verified: boolean;
  sizeBytes: number | null; error: string | null;
};
export type BuildMetadata = {
  version: string; sourcePath: string; builtAt: string; executablePath: string; bridgeConfigPath: string;
  loginIsolated: boolean; contextCapLifted: boolean; rendererPatched: boolean;
};
export type BuiltCopyStatus = {
  outputDir: string; built: boolean; archMismatch: boolean; executablePath: string; running: boolean; metadata: BuildMetadata | null;
};
export type CpaApiKeyOption = { key: string; masked: string; remark: string };
export type CpaEndpointSummary = {
  baseUrl: string; port: number; selectedApiKey: string; availableKeys: CpaApiKeyOption[];
};

type ModelConfigFields = {
  displayName?: string; contextTokens?: number; orchestratorContextTokens?: number;
  orchestratorOnly?: boolean; reasoningEfforts?: string[]; reasoningEffortsOverride?: string[];
  wireMode?: WireMode; supportsImages?: boolean;
};
type SourceEndpointInput = { source: ConnectionSource; baseUrl?: string; apiKey?: string };

export type PublicModelConnection = {
  id: string; source: ConnectionSource; model: string; displayName: string | null;
  baseUrl: string; hasApiKey: boolean; wireMode: WireMode; contextTokens: number;
  orchestratorContextTokens?: number | null; effectiveOrchestratorContextTokens: number;
  orchestratorOnly: boolean;
  reasoningEfforts: string[]; reasoningEffortsOverride?: string[] | null;
  defaultReasoningEfforts: string[]; supportsImages: boolean; enabled: boolean;
};
export type DiscoveredModel = { id: string; reasoningEfforts?: string[]; contextTokens?: number };
export type ModelTestResult = {
  ok: boolean; mode: ModelTestMode; wireUsed: string;
  message: string; responsePreview?: string | null; latencyMs: number;
};
export type CataloguePreviewEntry = {
  id: string; groupId: string; connectionId: string; displayName: string; placeholderModel: string;
  model: string; source: ConnectionSource; effort: string | null;
  contextTokens: number; orchestratorContextTokens: number; orchestratorOnly: boolean;
  maxTokens: number; maxOutputTokens: number;
  supportsImages: boolean; supportsThinking: boolean;
};
export type ExternalCallRecord = {
  at: string | null; model: string | null; providerModel?: string | null; reasoningEffort?: string | null;
  session: string | null; requestType: string | null;
  userTurns: number | null; systemUpdate: boolean | null;
  generations?: number | null; postAttempts?: number | null;
  promptTokens: number | null; cachedTokens: number | null; cacheWriteTokens: number | null;
  outputTokens?: number | null; reasoningTokens?: number | null;
  failed?: boolean | null; cancelled?: boolean | null; unofferedCalls?: number | null;
};
export type DiagnosticsSnapshot = {
  inventoryPath: string; callsPath: string; updatedAt: string | null;
  totalRequests: number; externalRequests: number; promptTokens: number; cachedTokens: number; cacheHitRate: number;
  recentCalls: ExternalCallRecord[]; cataloguePreview: CataloguePreviewEntry[];
};
export type LocalHistorySummary = {
  copyConversationCount: number; mergeableCount: number; alreadyInOriginalCount: number; fromBackup: boolean;
};
export type MergeHistoryResponse = {
  mergedConversations: number; skippedExisting: number; copiedFiles: number; status: AntigravityBridgeStatus;
};
export type AntigravityBridgeStatus = {
  platformSupported: boolean; runningUnderRosetta: boolean; supportedVersions: string[];
  bridgeRootDir: string; bridgeConfigPath: string; diagnosticsDir: string; profileDir: string;
  shareGeminiConfig: boolean; syncConversationHistory: boolean; syncMcpConfig: boolean; originalRunning: boolean;
  localHistory: LocalHistorySummary; source: SourceInspection; electron: ElectronCacheStatus;
  copy: BuiltCopyStatus; cpa: CpaEndpointSummary;
  connections: PublicModelConnection[]; diagnostics: DiagnosticsSnapshot;
};
export type SaveBridgeSettingsInput = {
  sourcePath?: string; outputDir?: string; electronArchivePath?: string;
  shareGeminiConfig?: boolean; syncConversationHistory?: boolean; syncMcpConfig?: boolean;
  defaultCpaApiKey?: string;
};
export type DiscoverModelsInput = SourceEndpointInput & { cpaApiKey?: string };
export type AddModelEntryInput = { id: string } & ModelConfigFields;
export type AddModelsInput = SourceEndpointInput & { models: AddModelEntryInput[] };
export type UpdateModelInput = AddModelEntryInput & {
  enabled?: boolean; clearOrchestratorContext?: boolean; resetReasoningEfforts?: boolean;
};

export const REASONING_EFFORT_OPTIONS = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] as const;
export const DEFAULT_REASONING_EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'] as const;

export const getAntigravityBridgeStatus = () => invoke<AntigravityBridgeStatus>('antigravity_bridge_get_status');
export const downloadAntigravityElectron = () => invoke<AntigravityBridgeStatus>('antigravity_bridge_download_electron');
export const buildAntigravityCopy = () => invoke<AntigravityBridgeStatus>('antigravity_bridge_build_copy');
export const removeAntigravityCopy = () => invoke<AntigravityBridgeStatus>('antigravity_bridge_remove_copy');
export const launchAntigravityCopy = () => invoke<AntigravityBridgeStatus>('antigravity_bridge_launch_copy');
export const saveAntigravityBridgeSettings = (settings: SaveBridgeSettingsInput) => invoke<AntigravityBridgeStatus>('antigravity_bridge_save_settings', { settings });
export const discoverAntigravityModels = (input: DiscoverModelsInput) => invoke<DiscoveredModel[]>('antigravity_bridge_discover_models', { input });
export const addAntigravityModels = (input: AddModelsInput) => invoke<AntigravityBridgeStatus>('antigravity_bridge_add_models', { input });
export const updateAntigravityModel = (input: UpdateModelInput) => invoke<AntigravityBridgeStatus>('antigravity_bridge_update_model', { input });
export const removeAntigravityModel = (id: string) => invoke<AntigravityBridgeStatus>('antigravity_bridge_remove_model', { id });
export const testAntigravityModel = (id: string, mode: ModelTestMode) => invoke<ModelTestResult>('antigravity_bridge_test_model', { id, mode });
export const openAntigravityDirectory = (target: BridgeDirectoryTarget) => invoke<void>('antigravity_bridge_open_directory', { target });
export const mergeAntigravityHistoryToOriginal = () => invoke<MergeHistoryResponse>('antigravity_bridge_merge_history_to_original');
export const getAntigravityDiagnostics = () => invoke<DiagnosticsSnapshot>('antigravity_bridge_get_diagnostics');
