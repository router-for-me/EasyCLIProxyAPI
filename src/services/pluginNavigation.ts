import { buildPluginResourceRoute, type PluginResourceEntry } from './pluginResources';
import { readJsonStorage, writeJsonStorage } from './storage';

/** `pluginLogo` is optional because entries cached by older versions do not have it. */
export type PluginNavEntry = Pick<PluginResourceEntry, 'pluginID' | 'menuIndex' | 'label' | 'description' | 'route'>
  & Partial<Pick<PluginResourceEntry, 'pluginLogo'>>;
export type PluginNavLayout = 'expanded' | 'collapsed';
export type PluginNavOverride = { layout: PluginNavLayout; auto: PluginNavLayout; count: number };

const CACHE_KEY = 'cpa-gui-plugin-nav-entries';
const ORDER_KEY = 'cpa-gui-plugin-nav-order';
const ROUTE_PREFIX = '/plugin-pages/';

export const isPluginRoute = (value: string): boolean => value.startsWith(ROUTE_PREFIX);
export const findPluginNavEntry = (entries: PluginNavEntry[], route: string): PluginNavEntry | undefined =>
  entries.find(e => e.route === route);
export const toPluginNavEntry = ({ pluginID, menuIndex, label, description, route, pluginLogo }: PluginResourceEntry): PluginNavEntry =>
  ({ pluginID, menuIndex, label, description, route, pluginLogo });

export function readPluginNavOrder(): string[] {
  const value = readJsonStorage<unknown>(ORDER_KEY, []);
  return Array.isArray(value) ? [...new Set(value.filter((r): r is string => typeof r === 'string' && isPluginRoute(r)))] : [];
}

export const writePluginNavOrder = (order: string[]) => { writeJsonStorage(ORDER_KEY, order); };

export function orderPluginNavEntries(entries: PluginNavEntry[], order: string[]): PluginNavEntry[] {
  const ranks = new Map(order.map((r, i) => [r, i]));
  return [...entries].sort((a, b) => (ranks.get(a.route) ?? order.length) - (ranks.get(b.route) ?? order.length));
}

export function mergePluginNavOrder(order: string[], visible: string[]): string[] {
  const visibleSet = new Set(visible);
  let i = 0;
  return [...order.map(r => visibleSet.has(r) ? visible[i++] : r), ...visible.slice(i)];
}

export function pluginNavLayout({ available, rowHeight, gap, padding, staticCount, pluginCount, compact }: {
  available: number; rowHeight: number; gap: number; padding: number; staticCount: number; pluginCount: number; compact: boolean;
}): PluginNavLayout {
  if (compact || pluginCount <= 0 || rowHeight <= 0) return 'expanded';
  const rows = staticCount + pluginCount;
  return rows * rowHeight + (rows - 1) * gap + padding <= available ? 'expanded' : 'collapsed';
}

export const resolvePluginNavLayout = (auto: PluginNavLayout, count: number, override: PluginNavOverride | null): PluginNavLayout =>
  override && override.auto === auto && override.count === count ? override.layout : auto;

const isNavEntry = (v: unknown): v is PluginNavEntry => {
  if (typeof v !== 'object' || v === null) return false;
  const e = v as Record<string, unknown>;
  return typeof e.pluginID === 'string' && Number.isInteger(e.menuIndex)
    && typeof e.label === 'string' && typeof e.description === 'string'
    && (e.pluginLogo === undefined || typeof e.pluginLogo === 'string')
    && e.route === buildPluginResourceRoute(e.pluginID, e.menuIndex as number);
};

export function readCachedPluginNavEntries(): PluginNavEntry[] {
  const parsed = readJsonStorage<unknown>(CACHE_KEY, []);
  return Array.isArray(parsed) ? parsed.filter(isNavEntry) : [];
}

export const writeCachedPluginNavEntries = (entries: PluginNavEntry[]) => { writeJsonStorage(CACHE_KEY, entries); };
