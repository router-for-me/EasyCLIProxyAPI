import { invoke } from './platform';

export type WireMode = 'auto' | 'chat_completions' | 'responses';
export type ConnectionSource = 'cpa' | 'custom';

export type SourceInspection = {
  path: string;
  exists: boolean;
  version: string | null;
  supportedVersion: boolean;
  hashVerified: boolean;
  message: string | null;
};

export type ElectronCacheStatus = {
  expectedVersion: string;
  archiveName: string;
  archivePath: string;
  checksumsPath: string;
  archiveExists: boolean;
  checksumsExists: boolean;
  verified: boolean;
  sizeBytes: number | null;
  error: string | null;
};

export type BuildMetadata = {
  version: string;
  sourcePath: string;
  builtAt: string;
  executablePath: string;
  bridgeConfigPath: string;
  loginIsolated: boolean;
  contextCapLifted: boolean;
  rendererPatched: boolean;
};

export type BuiltCopyStatus = {
  outputDir: string;
  built: boolean;
  executablePath: string;
  running: boolean;
  metadata: BuildMetadata | null;
};

export type CpaApiKeyOption = {
  key: string;
  masked: string;
  remark: string;
};

export type CpaEndpointSummary = {
  baseUrl: string;
  port: number;
  selectedApiKey: string;
  availableKeys: CpaApiKeyOption[];
};

export type PublicModelConnection = {
  id: string;
  source: ConnectionSource;
  model: string;
  displayName: string | null;
  baseUrl: string;
  hasApiKey: boolean;
  wireMode: WireMode;
  contextTokens: number;
  reasoningEfforts: string[];
  defaultReasoningEfforts: string[];
  supportsImages: boolean;
  enabled: boolean;
};

export type DiscoveredModel = {
  id: string;
  reasoningEfforts?: string[];
  contextTokens?: number;
};

export type ModelTestResult = {
  ok: boolean;
  mode: 'chat' | 'tools';
  wireUsed: string;
  message: string;
  responsePreview?: string | null;
  latencyMs: number;
};

export type CataloguePreviewEntry = {
  id: string;
  groupId: string;
  connectionId: string;
  displayName: string;
  placeholderModel: string;
  model: string;
  source: ConnectionSource;
  effort: string | null;
  contextTokens: number;
  maxTokens: number;
  maxOutputTokens: number;
  supportsImages: boolean;
  supportsThinking: boolean;
};

export type ExternalCallRecord = {
  at: string | null;
  model: string | null;
  session: string | null;
  requestType: string | null;
  userTurns: number | null;
  systemUpdate: boolean | null;
  promptTokens: number | null;
  cachedTokens: number | null;
  cacheWriteTokens: number | null;
};

export type DiagnosticsSnapshot = {
  inventoryPath: string;
  callsPath: string;
  updatedAt: string | null;
  totalRequests: number;
  externalRequests: number;
  promptTokens: number;
  cachedTokens: number;
  cacheHitRate: number;
  recentCalls: ExternalCallRecord[];
  cataloguePreview: CataloguePreviewEntry[];
};

export type LocalHistorySummary = {
  copyConversationCount: number;
  mergeableCount: number;
  alreadyInOriginalCount: number;
  fromBackup: boolean;
};

export type MergeHistoryResponse = {
  mergedConversations: number;
  skippedExisting: number;
  copiedFiles: number;
  status: AntigravityBridgeStatus;
};

export type AntigravityBridgeStatus = {
  platformSupported: boolean;
  supportedVersions: string[];
  bridgeRootDir: string;
  bridgeConfigPath: string;
  diagnosticsDir: string;
  profileDir: string;
  shareGeminiConfig: boolean;
  syncConversationHistory: boolean;
  originalRunning: boolean;
  localHistory: LocalHistorySummary;
  source: SourceInspection;
  electron: ElectronCacheStatus;
  copy: BuiltCopyStatus;
  cpa: CpaEndpointSummary;
  connections: PublicModelConnection[];
  diagnostics: DiagnosticsSnapshot;
};

export type SaveBridgeSettingsInput = {
  sourcePath?: string;
  outputDir?: string;
  electronArchivePath?: string;
  shareGeminiConfig?: boolean;
  syncConversationHistory?: boolean;
  defaultCpaApiKey?: string;
};

export type DiscoverModelsInput = {
  source: ConnectionSource;
  baseUrl?: string;
  apiKey?: string;
  cpaApiKey?: string;
};

export type AddModelEntryInput = {
  id: string;
  displayName?: string;
  reasoningEfforts?: string[];
  contextTokens?: number;
  wireMode?: WireMode;
  supportsImages?: boolean;
};

export type AddModelsInput = {
  source: ConnectionSource;
  baseUrl?: string;
  apiKey?: string;
  models: AddModelEntryInput[];
};

export type UpdateModelInput = {
  id: string;
  displayName?: string;
  contextTokens?: number;
  reasoningEfforts?: string[];
  wireMode?: WireMode;
  supportsImages?: boolean;
  enabled?: boolean;
};

export const REASONING_EFFORT_OPTIONS = [
  'none',
  'minimal',
  'low',
  'medium',
  'high',
  'xhigh',
  'max',
] as const;

export const DEFAULT_REASONING_EFFORTS = [
  'low',
  'medium',
  'high',
  'xhigh',
  'max',
] as const;

export async function getAntigravityBridgeStatus(): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_get_status');
}

export async function saveAntigravityBridgeSettings(
  settings: SaveBridgeSettingsInput,
): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_save_settings', { settings });
}

export async function discoverAntigravityModels(
  input: DiscoverModelsInput,
): Promise<DiscoveredModel[]> {
  return invoke<DiscoveredModel[]>('antigravity_bridge_discover_models', { input });
}

export async function addAntigravityModels(
  input: AddModelsInput,
): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_add_models', { input });
}

export async function updateAntigravityModel(
  input: UpdateModelInput,
): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_update_model', { input });
}

export async function removeAntigravityModel(
  id: string,
): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_remove_model', { id });
}

export async function testAntigravityModel(
  id: string,
  mode: 'chat' | 'tools',
): Promise<ModelTestResult> {
  return invoke<ModelTestResult>('antigravity_bridge_test_model', { id, mode });
}

export async function downloadAntigravityElectron(): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_download_electron');
}

export async function buildAntigravityCopy(): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_build_copy');
}

export async function removeAntigravityCopy(): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_remove_copy');
}

export async function launchAntigravityCopy(): Promise<AntigravityBridgeStatus> {
  return invoke<AntigravityBridgeStatus>('antigravity_bridge_launch_copy');
}

export async function openAntigravityDirectory(
  target: 'root' | 'copy' | 'diagnostics' | 'cache' | 'profile',
): Promise<void> {
  return invoke<void>('antigravity_bridge_open_directory', { target });
}

export async function mergeAntigravityHistoryToOriginal(): Promise<MergeHistoryResponse> {
  return invoke<MergeHistoryResponse>('antigravity_bridge_merge_history_to_original');
}

export async function getAntigravityDiagnostics(): Promise<DiagnosticsSnapshot> {
  return invoke<DiagnosticsSnapshot>('antigravity_bridge_get_diagnostics');
}
