import type { MessageKey } from '../i18n/resources';
import { readBoolStorage, readJsonStorage, writeBoolStorage, writeJsonStorage } from '../services/storage';

export type SidebarHubId =
  | 'home' | 'access' | 'credentials' | 'config' | 'account-switching'
  | 'agents' | 'usage' | 'plugins' | 'config-management' | 'versions';

export type SidebarHubDefinition = {
  id: SidebarHubId;
  labelKey?: MessageKey;
  pageIds: readonly string[];
  footer?: boolean;
};

export const ACCOUNT_SWITCHING_ENTRY_VISIBLE: boolean = false;

export const SIDEBAR_HUBS: readonly SidebarHubDefinition[] = [
  { id: 'home', pageIds: ['home'] },
  { id: 'access', labelKey: 'app.nav.hub.access', pageIds: ['api', 'oauth', 'routing'] },
  { id: 'credentials', labelKey: 'app.nav.hub.credentials', pageIds: ['auth-files', 'quota'] },
  { id: 'config', pageIds: ['config'] },
  { id: 'account-switching', pageIds: ['account-switching'] },
  { id: 'agents', labelKey: 'app.nav.hub.agents', pageIds: ['agents', 'mcp-skills', 'antigravity-manage'] },
  { id: 'usage', labelKey: 'app.nav.hub.usage', pageIds: ['usage-records', 'agent-usage', 'ranking'] },
  { id: 'plugins', pageIds: ['plugins'] },
  { id: 'config-management', pageIds: ['config-management'], footer: true },
  { id: 'versions', pageIds: ['versions'], footer: true },
] as const;

export function findHubForPage(pageId: string): SidebarHubDefinition | undefined {
  if (pageId.startsWith('/plugin-pages/')) return SIDEBAR_HUBS.find((hub) => hub.id === 'plugins');
  return SIDEBAR_HUBS.find((hub) => hub.pageIds.includes(pageId));
}

export const SIDEBAR_RAIL_KEY = 'cpa-gui.sidebar-rail.v1';
export const SIDEBAR_EXPANDED_HUBS_KEY = 'cpa-gui.sidebar-expanded-hubs.v1';
export const SIDEBAR_PLUGIN_EXPANDED_KEY = 'cpa-gui.sidebar-plugin-expanded.v1';

const EXPANDABLE_HUB_IDS = new Set<SidebarHubId>(
  SIDEBAR_HUBS.filter((hub) => hub.pageIds.length > 1).map((hub) => hub.id),
);
const isExpandableHubId = (value: unknown): value is SidebarHubId =>
  typeof value === 'string' && EXPANDABLE_HUB_IDS.has(value as SidebarHubId);

export const readSidebarRailCollapsed = (): boolean => readBoolStorage(SIDEBAR_RAIL_KEY, false);
export const writeSidebarRailCollapsed = (collapsed: boolean): void => { writeBoolStorage(SIDEBAR_RAIL_KEY, collapsed); };

export function readSidebarExpandedHubs(): Set<SidebarHubId> {
  const parsed = readJsonStorage<unknown>(SIDEBAR_EXPANDED_HUBS_KEY, null);
  return Array.isArray(parsed) ? new Set(parsed.filter(isExpandableHubId)) : new Set();
}

export function writeSidebarExpandedHubs(expanded: Iterable<SidebarHubId>): void {
  const valid = new Set<SidebarHubId>();
  for (const id of expanded) if (isExpandableHubId(id)) valid.add(id);
  writeJsonStorage(SIDEBAR_EXPANDED_HUBS_KEY, SIDEBAR_HUBS.filter((hub) => valid.has(hub.id)).map((hub) => hub.id));
}

export const readSidebarPluginNavExpanded = (): boolean => readBoolStorage(SIDEBAR_PLUGIN_EXPANDED_KEY, false);
export const writeSidebarPluginNavExpanded = (expanded: boolean): void => { writeBoolStorage(SIDEBAR_PLUGIN_EXPANDED_KEY, expanded); };
