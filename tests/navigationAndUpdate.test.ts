import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { appUpdateIndicatorState } from '../src/appUpdateModel';
import { canOpenAppPage, isAlwaysAvailablePage } from '../src/navigation';
import { oauthSubpages } from '../src/oauthNavigation';
import {
  ACCOUNT_SWITCHING_ENTRY_VISIBLE,
  readSidebarExpandedHubs,
  readSidebarPluginNavExpanded,
  readSidebarRailCollapsed,
  SIDEBAR_EXPANDED_HUBS_KEY,
  SIDEBAR_HUBS,
  SIDEBAR_PLUGIN_EXPANDED_KEY,
  SIDEBAR_RAIL_KEY,
  writeSidebarExpandedHubs,
  writeSidebarPluginNavExpanded,
  writeSidebarRailCollapsed,
  type SidebarHubId,
} from '../src/components/SidebarNavConfig';

describe('简易模式、首页、配置与版本管理导航', () => {
  test('内核停止时简易模式、首页、配置和版本管理始终可进入', () => {
    expect(isAlwaysAvailablePage('easy')).toBe(true);
    expect(isAlwaysAvailablePage('home')).toBe(true);
    expect(isAlwaysAvailablePage('versions')).toBe(true);
    expect(isAlwaysAvailablePage('config')).toBe(true);
    expect(isAlwaysAvailablePage('usage-records')).toBe(true);
    expect(canOpenAppPage('easy', false)).toBe(true);
    expect(canOpenAppPage('home', false)).toBe(true);
    expect(canOpenAppPage('versions', false)).toBe(true);
    expect(canOpenAppPage('config', false)).toBe(true);
    expect(canOpenAppPage('usage-records', false)).toBe(true);
    expect(canOpenAppPage('agents', false)).toBe(true);
    expect(isAlwaysAvailablePage('agents')).toBe(true);
    expect(canOpenAppPage('auth-files', false)).toBe(false);
    expect(canOpenAppPage('quota', false)).toBe(false);
  });

  test('内核运行后解锁其他功能页', () => {
    expect(canOpenAppPage('config', true)).toBe(true);
    expect(canOpenAppPage('agents', true)).toBe(true);
    expect(canOpenAppPage('auth-files', true)).toBe(true);
    expect(canOpenAppPage('quota', true)).toBe(true);
  });
});

describe('OAuth 子页面导航', () => {
  test('接入与路由包含 API 接入、OAuth 与路由编排，凭证与额度下方接快捷配置', () => {
    expect(oauthSubpages.map((page) => page.id)).toEqual(['login', 'acp']);
    expect(oauthSubpages.map((page) => page.labelKey)).toEqual([
      'oauth.title',
      'oauth.acp.tab',
    ]);
    const accessHub = SIDEBAR_HUBS.find((hub) => hub.id === 'access');
    const credentialsHub = SIDEBAR_HUBS.find((hub) => hub.id === 'credentials');
    const configHub = SIDEBAR_HUBS.find((hub) => hub.id === 'config');
    const settingsHub = SIDEBAR_HUBS.find((hub) => (hub.id as string) === 'settings');
    const configManagementHub = SIDEBAR_HUBS.find((hub) => hub.id === 'config-management');
    const versionsHub = SIDEBAR_HUBS.find((hub) => hub.id === 'versions');
    expect(accessHub?.pageIds).toEqual(['api', 'oauth', 'routing']);
    expect(credentialsHub?.pageIds).toEqual(['auth-files', 'quota']);
    expect(configHub?.pageIds).toEqual(['config']);
    expect(settingsHub).toBeUndefined();
    expect(configManagementHub).toEqual({ id: 'config-management', pageIds: ['config-management'], footer: true });
    expect(versionsHub).toEqual({ id: 'versions', pageIds: ['versions'], footer: true });
    expect(ACCOUNT_SWITCHING_ENTRY_VISIBLE).toBe(false);
  });
});

describe('软件与内核更新导航提示点', () => {
  test('任一组件有新版都显示橙点，处理中的蓝点优先', () => {
    expect(appUpdateIndicatorState(true, false, false)).toBe('available');
    expect(appUpdateIndicatorState(false, true, false)).toBe('available');
    expect(appUpdateIndicatorState(true, true, false)).toBe('available');
    expect(appUpdateIndicatorState(true, false, true)).toBe('processing');
    expect(appUpdateIndicatorState(false, true, true)).toBe('processing');
  });

  test('最新版或检查失败都不显示提示点', () => {
    expect(appUpdateIndicatorState(false, false, false)).toBeNull();
  });
});

describe('侧边栏展开状态持久化', () => {
  const store = new Map<string, string>();
  const originalWindow = (globalThis as { window?: unknown }).window;

  beforeEach(() => {
    store.clear();
    (globalThis as { window?: unknown }).window = {
      localStorage: {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: (key: string, value: string) => {
          store.set(key, value);
        },
        removeItem: (key: string) => {
          store.delete(key);
        },
      },
    };
  });

  afterEach(() => {
    if (originalWindow === undefined) {
      delete (globalThis as { window?: unknown }).window;
    } else {
      (globalThis as { window?: unknown }).window = originalWindow;
    }
  });

  test('多分组展开状态可按规范顺序存取并支持清空', () => {
    expect([...readSidebarExpandedHubs()]).toEqual([]);

    writeSidebarExpandedHubs(['usage', 'access', 'agents', 'usage']);
    expect(store.get(SIDEBAR_EXPANDED_HUBS_KEY)).toBe(JSON.stringify(['access', 'agents', 'usage']));
    expect([...readSidebarExpandedHubs()]).toEqual(['access', 'agents', 'usage']);

    writeSidebarExpandedHubs([]);
    expect(store.get(SIDEBAR_EXPANDED_HUBS_KEY)).toBe('[]');
    expect([...readSidebarExpandedHubs()]).toEqual([]);
  });

  test('过滤单页分组、非法项与损坏的 JSON', () => {
    writeSidebarExpandedHubs(['home', 'config', 'plugins', 'credentials', 'versions'] as SidebarHubId[]);
    expect([...readSidebarExpandedHubs()]).toEqual(['credentials']);

    store.set(SIDEBAR_EXPANDED_HUBS_KEY, JSON.stringify(['usage', 'unknown', 'home', 123, null, 'access']));
    expect([...readSidebarExpandedHubs()]).toEqual(['usage', 'access']);

    store.set(SIDEBAR_EXPANDED_HUBS_KEY, '{bad-json');
    expect([...readSidebarExpandedHubs()]).toEqual([]);

    store.set(SIDEBAR_EXPANDED_HUBS_KEY, JSON.stringify({ access: true }));
    expect([...readSidebarExpandedHubs()]).toEqual([]);
  });

  test('侧边栏收缩状态可读写且默认展开', () => {
    expect(readSidebarRailCollapsed()).toBe(false);

    writeSidebarRailCollapsed(true);
    expect(store.get(SIDEBAR_RAIL_KEY)).toBe('true');
    expect(readSidebarRailCollapsed()).toBe(true);

    writeSidebarRailCollapsed(false);
    expect(store.get(SIDEBAR_RAIL_KEY)).toBe('false');
    expect(readSidebarRailCollapsed()).toBe(false);

    store.set(SIDEBAR_RAIL_KEY, 'unexpected');
    expect(readSidebarRailCollapsed()).toBe(false);
  });

  test('插件子导航展开状态可读写且默认折叠', () => {
    expect(readSidebarPluginNavExpanded()).toBe(false);

    writeSidebarPluginNavExpanded(true);
    expect(store.get(SIDEBAR_PLUGIN_EXPANDED_KEY)).toBe('true');
    expect(readSidebarPluginNavExpanded()).toBe(true);

    writeSidebarPluginNavExpanded(false);
    expect(store.get(SIDEBAR_PLUGIN_EXPANDED_KEY)).toBe('false');
    expect(readSidebarPluginNavExpanded()).toBe(false);

    store.set(SIDEBAR_PLUGIN_EXPANDED_KEY, 'unexpected');
    expect(readSidebarPluginNavExpanded()).toBe(false);
  });

  test('localStorage 不可用时安全降级不抛错', () => {
    (globalThis as { window?: unknown }).window = {
      get localStorage(): never {
        throw new Error('storage blocked');
      },
    };
    expect([...readSidebarExpandedHubs()]).toEqual([]);
    expect(readSidebarRailCollapsed()).toBe(false);
    expect(readSidebarPluginNavExpanded()).toBe(false);
    expect(() => writeSidebarExpandedHubs(['access', 'usage'])).not.toThrow();
    expect(() => writeSidebarRailCollapsed(true)).not.toThrow();
    expect(() => writeSidebarPluginNavExpanded(true)).not.toThrow();
  });
});
