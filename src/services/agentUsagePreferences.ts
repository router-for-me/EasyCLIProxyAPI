import { usagePreferences } from './usagePreferences';

export const AGENT_USAGE_REFRESH_INTERVAL_KEY = 'cpa-gui.usage-agent-refresh-interval.v1';
export const AGENT_USAGE_AUTO_SYNC_NOTICE_DISMISSED_KEY = 'cpa-gui.usage-agent-auto-sync-notice-dismissed.v1';
export const DEFAULT_AGENT_USAGE_REFRESH_INTERVAL = 0;

export const AGENT_USAGE_REFRESH_INTERVALS = [0, 300_000, 900_000, 1_800_000, 3_600_000] as const;

export type AgentUsageRefreshInterval = (typeof AGENT_USAGE_REFRESH_INTERVALS)[number];

export const AGENT_USAGE_INTERVAL_LABEL_KEYS = {
  0: 'usage.agentUsage.refreshFrequency.off',
  300000: 'usage.agentUsage.refreshFrequency.5m',
  900000: 'usage.agentUsage.refreshFrequency.15m',
  1800000: 'usage.agentUsage.refreshFrequency.30m',
  3600000: 'usage.agentUsage.refreshFrequency.1h',
} as const satisfies Record<AgentUsageRefreshInterval, string>;

export function loadAgentUsageRefreshInterval(): AgentUsageRefreshInterval {
  const stored = usagePreferences.getItem(AGENT_USAGE_REFRESH_INTERVAL_KEY);
  if (stored === null || stored.trim() === '') return DEFAULT_AGENT_USAGE_REFRESH_INTERVAL;
  const value = Number(stored);
  return AGENT_USAGE_REFRESH_INTERVALS.includes(value as AgentUsageRefreshInterval)
    ? value as AgentUsageRefreshInterval
    : DEFAULT_AGENT_USAGE_REFRESH_INTERVAL;
}

export function saveAgentUsageRefreshInterval(value: AgentUsageRefreshInterval) {
  usagePreferences.setItem(AGENT_USAGE_REFRESH_INTERVAL_KEY, String(value));
}

export function isAgentUsageAutoSyncNoticeDismissed(): boolean {
  return usagePreferences.getItem(AGENT_USAGE_AUTO_SYNC_NOTICE_DISMISSED_KEY) === '1';
}

export function dismissAgentUsageAutoSyncNotice() {
  usagePreferences.setItem(AGENT_USAGE_AUTO_SYNC_NOTICE_DISMISSED_KEY, '1');
}

export function shouldSyncAgentUsageOnOpen(interval: AgentUsageRefreshInterval): boolean {
  return interval !== 0;
}

export function shouldShowAgentUsageAutoSyncHint(interval: AgentUsageRefreshInterval): boolean {
  return interval > 0;
}

export function shouldShowGlobalAgentUsageAutoSyncNotice(
  interval: AgentUsageRefreshInterval,
  dismissed: boolean,
): boolean {
  return interval > 0 && !dismissed;
}
