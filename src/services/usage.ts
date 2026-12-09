import type { GenerationSpeedMode } from './usageMetrics';
import type { UsageTimelinePoint } from './usageTrend';
import { invoke as nativeInvoke } from './platform';
import { selectedTargetRevision } from './remoteCpa';

export const invokeUsage = <T>(command: string, args?: Record<string, unknown>) =>
  nativeInvoke<T>(command, { ...args, targetRevision: selectedTargetRevision() });

export type UsageEventPage = { items: UsageRecord[]; total: number; page: number; pageSize: number; totalPages: number };
export type UsageRecord = {
  id: string; row_id: string; request_id?: string; timestamp: string; latency_ms: number; ttft_ms: number | null;
  source: string; source_display: string; auth_index?: string; client_agent?: string | null;
  failed: boolean; canceled: boolean; failure_status: number; failure_body: string;
  provider: string; auth_type?: string; model: string; response_model?: string;
  cost?: { total: number; pricing_model: string } | null;
  alias: string; reasoning_effort: string; service_tier?: string; response_service_tier?: string;
  endpoint: string; api_key_hash: string; api_key_display: string; api_key_remark: string;
  /** Absent for older records, loopback-only listeners, or requests without a trustworthy address. */
  recorded_client_ip?: string | null; recorded_client_ip_kind?: 'peer' | 'forwarded' | 'proxy-peer' | null;
  tokens: { input_tokens: number; output_tokens: number; reasoning_tokens: number; cache_read_tokens: number; cache_creation_tokens: number; total_tokens: number };
};
/** Translation key describing what the recorded client address means. */
export const usageClientIpMeaningKey = (record: Pick<UsageRecord, 'recorded_client_ip' | 'recorded_client_ip_kind'>) =>
  !record.recorded_client_ip ? 'usage.clientIp.none' as const
    : record.recorded_client_ip_kind === 'forwarded' ? 'usage.clientIp.forwarded' as const
      : record.recorded_client_ip_kind === 'proxy-peer' ? 'usage.clientIp.proxyPeer' as const : 'usage.clientIp.peer' as const;
export type UsageQuery = {
  start?: string; end?: string; model?: string; provider?: string; source?: string; upstream?: string;
  api_key_hash?: string; failed?: boolean; canceled?: boolean; page?: number; page_size?: number;
};
export type UsageEventQuery = UsageQuery;
export type CollectorStatus = { state: 'waiting-core' | 'disabled' | 'collecting' | 'error'; message: string; lastCollectedAt: string | null; totalRecords: number };
export type UsageCategory = { key: string; label: string; requests: number; failures: number; tokens: number };
export type UsageAnalysis = { models: UsageCategory[]; providers: UsageCategory[]; sources: UsageCategory[]; apiKeys: UsageCategory[]; upstreams?: (UsageCategory & { provider: string })[] };
export type TimelinePoint = UsageTimelinePoint;
export type UsageOverview = {
  totalRequests: number; successCount: number; failureCount: number; canceledCount: number; successRate: number;
  inputTokens: number; outputTokens: number; reasoningTokens: number; cacheReadTokens: number; cacheCreationTokens: number; totalTokens: number;
  rpm: number; tpm: number; tps: number; tpsSampleCount: number; averageLatencyMs: number; cacheHitRate: number;
  estimatedCost: number; pricedRequests: number; timeline: TimelinePoint[];
};
export type ModelPrice = {
  model: string; prompt: number; completion: number; cacheRead: number; cacheCreation: number;
  promptConfigured: boolean; completionConfigured: boolean; cacheReadConfigured: boolean; cacheCreationConfigured: boolean;
  source: string; sourceModelId: string; updatedAtMs: number;
};
export type UsagePriceRow = {
  model: string; requests: number; inputTokens: number; outputTokens: number; cacheReadTokens: number;
  cacheCreationTokens: number; totalTokens: number; estimatedCost: number; price: ModelPrice | null;
};
export type UsagePricing = { rows: UsagePriceRow[]; totalCost: number; totalRequests: number; pricedRequests: number; savedPrices: number };
export type UsageStorageSettings = { maxDatabaseSizeMb: number; databaseSizeBytes: number; totalRecords: number; deletedRecords: number };
export type UsageRepairResult = { scanned: number; repaired: number; deleted: number; backupPath: string | null };
export type ModelPriceSyncPreview = { source: string; sourceUrl: string; matches: ModelPrice[]; unmatched: string[] };
export type ModelPriceSyncResult = { imported: number };

export const getUsageEvents = (args: { query: UsageEventQuery }) => invokeUsage<UsageEventPage>('get_usage_events', args);
export const saveUsageEventsExport = (args: { path: string; contents: string }) => invokeUsage<void>('save_usage_events_export', args);
export const getUsageCollectorStatus = () => invokeUsage<CollectorStatus>('get_usage_collector_status');
export const getUsageAnalysis = (args: { query: UsageQuery }) => invokeUsage<UsageAnalysis>('get_usage_analysis', args);
export const getUsageOverview = (args: { query: UsageQuery; speedMode?: GenerationSpeedMode }) =>
  invokeUsage<UsageOverview>('get_usage_overview', { query: { ...args.query, speed_mode: args.speedMode } });
export const getUsagePricing = (args: { query: UsageQuery }) => invokeUsage<UsagePricing>('get_usage_pricing', args);
export const getUsageStorageSettings = () => invokeUsage<UsageStorageSettings>('get_usage_storage_settings');
export const saveUsageStorageSettings = (args: { maxDatabaseSizeMb: number }) => invokeUsage<UsageStorageSettings>('save_usage_storage_settings', args);
export const shrinkUsageDatabase = (args: { targetDatabaseSizeMb: number }) => invokeUsage<UsageStorageSettings>('shrink_usage_database', args);
export const repairUsageCacheRecords = () => invokeUsage<UsageRepairResult>('repair_usage_cache_records');
export const saveUsageModelPrice = (args: { price: ModelPrice }) => invokeUsage<void>('save_usage_model_price', args);
export const deleteUsageModelPrice = (args: { model: string }) => invokeUsage<void>('delete_usage_model_price', args);
export const previewUsageModelPrices = (args: { query: UsageQuery; source: 'models-dev' | 'litellm' }) =>
  invokeUsage<ModelPriceSyncPreview>('preview_usage_model_prices', args);
export const applyUsageModelPrices = (args: { prices: ModelPrice[] }) => invokeUsage<ModelPriceSyncResult>('apply_usage_model_prices', args);
