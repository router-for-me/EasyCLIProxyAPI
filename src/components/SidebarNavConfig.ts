import type { MessageKey } from '../i18n/resources';

export type SidebarHubId =
  | 'home'
  | 'access'
  | 'credentials'
  | 'config'
  | 'account-switching'
  | 'agents'
  | 'usage'
  | 'plugins'
  | 'config-management'
  | 'versions';

/**
 * A sidebar entry. Single-page hubs render as a plain row; multi-page hubs
 * render as an expandable group whose pages can be revealed inline alongside
 * other expanded hubs.
 */
export type SidebarHubDefinition = {
  id: SidebarHubId;
  /** Only multi-page hubs need their own label; single-page hubs use the page label. */
  labelKey?: MessageKey;
  pageIds: readonly string[];
  /** Pinned below a divider at the bottom of the list. */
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

function isExpandableHubId(value: unknown): value is SidebarHubId {
  return typeof value === 'string' && EXPANDABLE_HUB_IDS.has(value as SidebarHubId);
}

export function readSidebarRailCollapsed(): boolean {
  try {
    return window.localStorage.getItem(SIDEBAR_RAIL_KEY) === 'true';
  } catch {
    return false;
  }
}

export function writeSidebarRailCollapsed(collapsed: boolean): void {
  try {
    window.localStorage.setItem(SIDEBAR_RAIL_KEY, String(collapsed));
  } catch {
    /* ignore storage failures */
  }
}

export function readSidebarExpandedHubs(): Set<SidebarHubId> {
  try {
    const raw = window.localStorage.getItem(SIDEBAR_EXPANDED_HUBS_KEY);
    if (!raw) return new Set();
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter(isExpandableHubId));
  } catch {
    return new Set();
  }
}

export function writeSidebarExpandedHubs(expanded: Iterable<SidebarHubId>): void {
  try {
    const valid = new Set<SidebarHubId>();
    for (const id of expanded) {
      if (isExpandableHubId(id)) valid.add(id);
    }
    const ordered = SIDEBAR_HUBS
      .filter((hub) => valid.has(hub.id))
      .map((hub) => hub.id);
    window.localStorage.setItem(SIDEBAR_EXPANDED_HUBS_KEY, JSON.stringify(ordered));
  } catch {
    /* ignore storage failures */
  }
}

export function readSidebarPluginNavExpanded(): boolean {
  try {
    return window.localStorage.getItem(SIDEBAR_PLUGIN_EXPANDED_KEY) === 'true';
  } catch {
    return false;
  }
}

export function writeSidebarPluginNavExpanded(expanded: boolean): void {
  try {
    window.localStorage.setItem(SIDEBAR_PLUGIN_EXPANDED_KEY, String(expanded));
  } catch {
    /* ignore storage failures */
  }
}
