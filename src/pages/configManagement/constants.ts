import type { ComponentType } from 'react';
import {
  IconCode, IconKey, IconNetwork, IconSatellite, IconScrollText, IconShield, IconSlidersHorizontal, type IconProps,
} from './icons';
import type { VisualConfigFieldPath } from './visualConfig';
import { CONFIG_FIELD_SEARCH_INDEX, type VisualSectionId } from './searchIndex';

export type ConfigEditorMode = 'visual' | 'source';
export type ConfigTabId = 'common' | VisualSectionId;

const CONFIG_SECTION_IDS = ['connectivity', 'network', 'logging', 'streaming', 'advanced', 'payload'] as const satisfies readonly VisualSectionId[];
export const CONFIG_TAB_IDS: readonly ConfigTabId[] = ['common', ...CONFIG_SECTION_IDS];

export const SECTION_INDEX_LABELS: Record<VisualSectionId, string> = {
  connectivity: '01', network: '02', logging: '03', streaming: '04', advanced: '05', payload: '06',
};

export const CONFIG_TAB_ICONS: Record<ConfigTabId, ComponentType<IconProps>> = {
  common: IconSlidersHorizontal, connectivity: IconKey, network: IconNetwork,
  logging: IconScrollText, streaming: IconSatellite, advanced: IconShield, payload: IconCode,
};

export const COMMON_FIELD_IDS = ['host', 'port', 'apiKeys', 'proxyUrl', 'debug', 'loggingToFile'] as const;

export const SECTION_VALIDATION_FIELDS: Record<VisualSectionId, readonly VisualConfigFieldPath[]> = {
  connectivity: ['port', 'trustedProxies', 'discoveryServiceType'],
  network: ['requestRetry', 'maxRetryCredentials', 'maxRetryInterval', 'authAutoRefreshWorkers', 'transientErrorCooldownSeconds', 'videoResultAuthCacheTTL'],
  logging: ['errorLogsMaxFiles', 'logsMaxTotalSizeMb', 'redisUsageQueueRetentionSeconds'],
  streaming: ['streaming.keepaliveSeconds', 'streaming.bootstrapRetries', 'streaming.nonstreamKeepaliveInterval'],
  advanced: ['claudeHeaderTimezone', 'codexStreamBootstrapTimeout', 'antigravityConnectionPoolIdleTimeout', 'antigravityConnectionPoolMaxIdleConnsPerHost', 'codexLiveMediaRelayMaxSessions', 'codexLiveMediaRelayPublicIP', 'codexLiveMediaRelayUDPPortMin', 'codexLiveMediaRelayUDPPortMax', 'codexLiveMediaRelayICEServers'],
  payload: [],
};

const FIELD_VALUE_KEY_OVERRIDES: Record<string, readonly string[]> = {
  apiKeys: ['apiKeysText'],
  streamingKeepaliveSeconds: ['streaming.keepaliveSeconds'],
  streamingBootstrapRetries: ['streaming.bootstrapRetries'],
  streamingNonstreamKeepalive: ['streaming.nonstreamKeepaliveInterval'],
};

export const FIELD_VALUE_KEYS: Record<string, readonly string[]> = Object.fromEntries(
  CONFIG_FIELD_SEARCH_INDEX.map(({ fieldId }) => [fieldId, FIELD_VALUE_KEY_OVERRIDES[fieldId] ?? [fieldId]]),
);
