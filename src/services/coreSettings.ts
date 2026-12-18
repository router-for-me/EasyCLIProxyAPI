import type { SensitivePattern } from './sensitivePatterns';
import { invoke as nativeInvoke } from './platform';
import { remoteTargetRevision } from './remoteCpa';

export function invokeCoreSetting<Result>(operation: string, args: Record<string, unknown> = {}): Promise<Result> {
  const revision = remoteTargetRevision();
  if (revision === undefined || operation.endsWith('software_settings') || operation === 'open_core_logs_directory') return nativeInvoke(operation, args);
  return nativeInvoke('remote_core_settings', { revision, operation, args });
}

export type SensitiveWordsSettings = {
  antigravitySensitivePatternsReplace: SensitivePattern[];
  devinSensitivePatternsReplace: SensitivePattern[];
  antigravitySensitiveWords: string[];
  devinSensitiveWords: string[];
  antigravitySensitiveWordsReplace: Record<string, string>;
  devinSensitiveWordsReplace: Record<string, string>;
};

export type CoreApiKey = { apiKey: string; remark: string };
export type CloseBehavior = 'ask' | 'exit' | 'minimize-to-tray';
export type AgentTerminalOption = { id: string; label: string };
export type CoreTlsSettings = { enabled: boolean; cert: string; key: string };

export type CoreConfigSettings = {
  managementSecretConfigured: boolean;
  managementSecretIsLegacyDefault?: boolean;
  managementSecretReadable?: boolean;
  managementSecretMasked?: string | null;
  apiKeys: CoreApiKey[];
  debug: boolean;
  commercialMode: boolean;
  loggingToFile: boolean;
  logsMaxTotalSizeMb: number;
  errorLogsMaxFiles: number;
  usageStatisticsEnabled: boolean;
  redisUsageQueueRetentionSeconds: number;
  host: string;
  port: number;
  allowLan: boolean;
  routingStrategy: string;
  proxyUrl: string;
  proxyOverride: boolean;
  routingSessionAffinity: boolean;
  routingSessionAffinityTtl: string;
  disableCooling: boolean;
  requestRetry: number;
  maxRetryCredentials: number;
  maxRetryInterval: number;
  streamingBootstrapRetries: number;
};

export type SoftwareSettings = {
  closeBehavior: CloseBehavior;
  autostartEnabled: boolean;
  startCoreOnLaunch: boolean;
  silentStartEnabled: boolean;
  defaultTerminal: string;
  availableTerminals: AgentTerminalOption[];
};

export const getCoreSensitiveWordsSettings = (): Promise<SensitiveWordsSettings> => invokeCoreSetting('get_core_sensitive_words_settings');
export const saveCoreSensitiveWordsSettings = (args: { expected?: unknown; settings: SensitiveWordsSettings }): Promise<SensitiveWordsSettings> => invokeCoreSetting('save_core_sensitive_words_settings', args);
export const getCoreConfigSettings = (): Promise<CoreConfigSettings> => invokeCoreSetting('get_core_config_settings');
export const getCoreManagementSecretKey = (): Promise<string | null> => invokeCoreSetting('get_core_management_secret_key');
export const setCoreManagementSecretKey = (args: { secretKey: string }): Promise<CoreConfigSettings> => invokeCoreSetting('set_core_management_secret_key', args);
export const getSoftwareSettings = (): Promise<SoftwareSettings> => invokeCoreSetting('get_software_settings');
export const getCoreTlsSettings = (): Promise<CoreTlsSettings> => invokeCoreSetting('get_core_tls_settings');
export const saveCoreProxySettings = (proxyUrl: string, proxyOverride: boolean): Promise<CoreConfigSettings> => invokeCoreSetting('set_core_proxy_url', { proxyUrl, proxyOverride });
export const updateCoreApiKey = (args: { originalApiKey: string; apiKey: string; remark: string }): Promise<CoreConfigSettings> => invokeCoreSetting('update_core_api_key', args);
export const addCoreApiKey = (args: { apiKey: string; remark: string }): Promise<CoreConfigSettings> => invokeCoreSetting('add_core_api_key', args);
export const deleteCoreApiKey = (args: { apiKey: string }): Promise<CoreConfigSettings> => invokeCoreSetting('delete_core_api_key', args);
export const saveCoreLoggingSettings = (args: { expected?: unknown; settings: Pick<CoreConfigSettings, 'debug' | 'commercialMode' | 'loggingToFile' | 'logsMaxTotalSizeMb' | 'errorLogsMaxFiles' | 'usageStatisticsEnabled' | 'redisUsageQueueRetentionSeconds'> }): Promise<CoreConfigSettings> => invokeCoreSetting('save_core_logging_settings', args);
export const openCoreLogsDirectory = (): Promise<void> => invokeCoreSetting('open_core_logs_directory');
export const saveCoreTlsSettings = (args: { expected?: unknown; settings: CoreTlsSettings }): Promise<CoreTlsSettings> => invokeCoreSetting('save_core_tls_settings', args);
export const setCoreRoutingStrategy = (args: { expected?: unknown; strategy: string }): Promise<CoreConfigSettings> => invokeCoreSetting('set_core_routing_strategy', args);
export const saveNetworkEndpointSettings = (args: { expected?: unknown; settings: { host: string; port: number; proxyUrl: string; proxyOverride: boolean } | { host: string; port: number } }): Promise<CoreConfigSettings> => invokeCoreSetting('save_network_endpoint_settings', args);
export const saveRetrySettings = (args: { expected?: unknown; settings: Pick<CoreConfigSettings, 'disableCooling' | 'requestRetry' | 'maxRetryCredentials' | 'maxRetryInterval' | 'streamingBootstrapRetries'> }): Promise<CoreConfigSettings> => invokeCoreSetting('save_retry_settings', args);
export const saveSessionRoutingSettings = (args: { expected?: unknown; settings: Pick<CoreConfigSettings, 'routingSessionAffinity' | 'routingSessionAffinityTtl'> }): Promise<CoreConfigSettings> => invokeCoreSetting('save_session_routing_settings', args);
export const saveSoftwareSettings = (args: { settings: Omit<SoftwareSettings, 'availableTerminals'> }): Promise<SoftwareSettings> => invokeCoreSetting('save_software_settings', args);
