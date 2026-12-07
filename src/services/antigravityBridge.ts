import { invoke } from './platform';

export type WireMode = 'auto' | 'chat_completions' | 'responses';
export type ConnectionSource = 'cpa' | 'custom';
export type ModelTestMode = 'chat' | 'tools';
export type BridgeDirectoryTarget = 'root' | 'copy' | 'diagnostics' | 'cache' | 'profile';

export type SourceInspection = {
  path: string; exists: boolean; version: string | null;
  supportedVersion: boolean; hashVerified: boolean; message: string | null;
};
export type ElectronCacheStatus = {
  expectedVersion: string; archiveName: string; archivePath: string; checksumsPath: string;
  archiveExists: boolean; checksumsExists: boolean; verified: boolean;
  sizeBytes: number | null; error: string | null;
};
export type BuildMetadata = {
  version: string; sourcePath: string; builtAt: string; executablePath: string; bridgeConfigPath: string;
  loginIsolated: boolean; contextCapLifted: boolean; rendererPatched: boolean;
};
export type BuiltCopyStatus = {
  outputDir: string; built: boolean; executablePath: string; running: boolean; metadata: BuildMetadata | null;
};
export type CpaApiKeyOption = { key: string; masked: string; remark: string };
export type CpaEndpointSummary = {
  baseUrl: string; port: number; selectedApiKey: string; availableKeys: CpaApiKeyOption[];
};

type ModelConfigFields = {
  displayName?: string; contextTokens?: number; reasoningEfforts?: string[];
  wireMode?: WireMode; supportsImages?: boolean;
};
type SourceEndpointInput = { source: ConnectionSource; baseUrl?: string; apiKey?: string };

export type PublicModelConnection = {
  id: string; source: ConnectionSource; model: string; displayName: string | null;
  baseUrl: string; hasApiKey: boolean; wireMode: WireMode; contextTokens: number;
  reasoningEfforts: string[]; defaultReasoningEfforts: string[]; supportsImages: boolean; enabled: boolean;
};
export type DiscoveredModel = { id: string; reasoningEfforts?: string[]; contextTokens?: number };
export type ModelTestResult = {
  ok: boolean; mode: ModelTestMode; wireUsed: string;
  message: string; responsePreview?: string | null; latencyMs: number;
};
export type CataloguePreviewEntry = {
  id: string; groupId: string; connectionId: string; displayName: string; placeholderModel: string;
  model: string; source: ConnectionSource; effort: string | null;
  contextTokens: number; maxTokens: number; maxOutputTokens: number;
  supportsImages: boolean; supportsThinking: boolean;
};
export type ExternalCallRecord = {
  at: string | null; model: string | null; session: string | null; requestType: string | null;
  userTurns: number | null; systemUpdate: boolean | null;
  promptTokens: number | null; cachedTokens: number | null; cacheWriteTokens: number | null;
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
  platformSupported: boolean; supportedVersions: string[];
  bridgeRootDir: string; bridgeConfigPath: string; diagnosticsDir: string; profileDir: string;
  shareGeminiConfig: boolean; syncConversationHistory: boolean; originalRunning: boolean;
  localHistory: LocalHistorySummary; source: SourceInspection; electron: ElectronCacheStatus;
  copy: BuiltCopyStatus; cpa: CpaEndpointSummary;
  connections: PublicModelConnection[]; diagnostics: DiagnosticsSnapshot;
};
export type SaveBridgeSettingsInput = {
  sourcePath?: string; outputDir?: string; electronArchivePath?: string;
  shareGeminiConfig?: boolean; syncConversationHistory?: boolean; defaultCpaApiKey?: string;
};
export type DiscoverModelsInput = SourceEndpointInput & { cpaApiKey?: string };
export type AddModelEntryInput = { id: string } & ModelConfigFields;
export type AddModelsInput = SourceEndpointInput & { models: AddModelEntryInput[] };
export type UpdateModelInput = AddModelEntryInput & { enabled?: boolean };

export const REASONING_EFFORT_OPTIONS = ['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] as const;
export const DEFAULT_REASONING_EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'] as const;

const call = <T,>(cmd: string, args?: Record<string, unknown>) => invoke<T>(`antigravity_bridge_${cmd}`, args);
const statusCmd = (cmd: string) => () => call<AntigravityBridgeStatus>(cmd);

export const getAntigravityBridgeStatus = statusCmd('get_status');
export const downloadAntigravityElectron = statusCmd('download_electron');
export const buildAntigravityCopy = statusCmd('build_copy');
export const removeAntigravityCopy = statusCmd('remove_copy');
export const launchAntigravityCopy = statusCmd('launch_copy');
export const saveAntigravityBridgeSettings = (settings: SaveBridgeSettingsInput) => call<AntigravityBridgeStatus>('save_settings', { settings });
export const discoverAntigravityModels = (input: DiscoverModelsInput) => call<DiscoveredModel[]>('discover_models', { input });
export const addAntigravityModels = (input: AddModelsInput) => call<AntigravityBridgeStatus>('add_models', { input });
export const updateAntigravityModel = (input: UpdateModelInput) => call<AntigravityBridgeStatus>('update_model', { input });
export const removeAntigravityModel = (id: string) => call<AntigravityBridgeStatus>('remove_model', { id });
export const testAntigravityModel = (id: string, mode: ModelTestMode) => call<ModelTestResult>('test_model', { id, mode });
export const openAntigravityDirectory = (target: BridgeDirectoryTarget) => call<void>('open_directory', { target });
export const mergeAntigravityHistoryToOriginal = () => call<MergeHistoryResponse>('merge_history_to_original');
export const getAntigravityDiagnostics = () => call<DiagnosticsSnapshot>('get_diagnostics');
