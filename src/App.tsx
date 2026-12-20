import { Switch } from './components/Switch';
import { onWindowsCloseRequested } from './services/events';
import {
  openExternalUrl,
  getGuiSettings,
  resolveWindowsCloseRequest as resolveWindowsCloseRequestCommand,
} from './services/appSettings';
import type { WindowsCloseAction } from './services/appSettings';
import { closePluginWebview } from './services/pluginWebview';
import { WindowFrame } from './components/WindowFrame';
import { GlobalNoticeViewport, MessageNotice, publishGlobalNotice } from './appNotice';
import { ThemeSelector } from './components/ThemeSelector';
import { PluginNavIcon } from './components/PluginNavIcon';
import { Fragment, lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type SyntheticEvent } from 'react';
import {
  Activity,
  ArrowLeftRight,
  Bot,
  Cable,
  ChartColumn,
  Check,
  ChevronLeft,
  ChevronRight,
  ChevronsUpDown,
  Eye,
  EyeOff,
  FileKey,
  FileSliders,
  Gauge,
  GitBranch,
  History,
  House,
  KeyRound,
  Languages,
  Lock,
  LogIn,
  Menu,
  MessageCircle,
  Network,
  Orbit,
  PackageOpen,
  Blocks,
  Puzzle,
  Search,
  ServerCog,
  Settings,
  Sprout,
  Trophy,
  X,
  type LucideIcon,
} from 'lucide-react';
import appLogo from './assets/logo.jpg';
import { CoreRuntimeProvider, useCoreRuntime } from './coreRuntime';
import { openCoreConfigDirectory, restartCoreProcess, startCoreProcess, stopCoreProcess } from './services/coreLifecycle';
import type { SettingsCategory } from './services/settingsNavigation';
import { CoreUpdateProvider, useCoreUpdate } from './coreUpdate';
import { KernelPage } from './pages/Kernel';
import {
  ACCOUNT_SWITCHING_ENTRY_VISIBLE,
  findHubForPage,
  readSidebarExpandedHubs,
  readSidebarPluginNavExpanded,
  readSidebarRailCollapsed,
  SIDEBAR_HUBS,
  writeSidebarExpandedHubs,
  writeSidebarPluginNavExpanded,
  writeSidebarRailCollapsed,
  type SidebarHubId,
} from './components/SidebarNavConfig';
import { usePluginNavEntries } from './usePluginNavEntries';
import { useCredentialSignInWatch, useSignInAlerts } from './components/useCredentialSignIn';
import {
  findPluginNavEntry,
  isPluginRoute,
  orderPluginNavEntries,
  readPluginNavOrder,
  type PluginNavLayout,
} from './services/pluginNavigation';
import { languageOptions, useI18n } from './i18n';
import { AppUpdateDialog, AppUpdateProvider, useAppUpdate } from './appUpdate';
import { appUpdateIndicatorState } from './appUpdateModel';
import { forgetUpdatedPlugins, pluginUpdateIndicatorState } from './pluginUpdateModel';
import {
  canOpenAppPage,
  requestAppNavigation,
} from './navigation';
import { useThemePreference } from './theme';
import { usePrivacyMode } from './privacy';
import { ConfirmationProvider } from './components/ConfirmationDialog';
import { Dialog } from './components/Dialog';
import { Notice } from './components/Notice';
import { clampCoord, registerOverlay } from './components/overlayStack';
import { WorkspaceScrollbars } from './components/WorkspaceScrollbars';
import { EmptyState } from './components/EmptyState';
import { PageLoadingSkeleton } from './components/Skeleton';
import { CpaConnectionDialog, CpaWorkspaceTarget } from './pages/RemoteCpaPage';
import { getCpaConnection, type CpaConnection } from './services/remoteCpa';
import { hasBackend, isWebUi } from './services/platform';
import {
  AGENT_USAGE_INTERVAL_LABEL_KEYS,
  dismissAgentUsageAutoSyncNotice,
  isAgentUsageAutoSyncNoticeDismissed,
  loadAgentUsageRefreshInterval,
  saveAgentUsageRefreshInterval,
  shouldShowGlobalAgentUsageAutoSyncNotice,
  type AgentUsageRefreshInterval,
} from './services/agentUsagePreferences';
import { usagePreferences } from './services/usagePreferences';
import type { PluginPageTab } from './pages/PluginsPage';

const PLUGIN_CHILDREN_ID = 'nav-plugin-children';
const CommandPalette = lazy(() => import('./components/CommandPalette').then((m) => ({ default: m.CommandPalette })));
const PluginNavChildren = lazy(() => import('./components/SidebarPluginNav').then((m) => ({ default: m.PluginNavChildren })));
const WebAccountControls = lazy(() => import('./components/WebLoginScreen').then((m) => ({ default: m.WebAccountControls })));
const ServerPathPickerHost = lazy(() => import('./components/ServerPathPickerModal').then((m) => ({ default: m.ServerPathPickerHost })));

const QQ_CONTACT_URL = 'https://qm.qq.com/q/3queDaIG';
const DISCORD_SERVER_URL = 'https://discord.gg/PxvX4D9kgs';
const ConfigPanelPage = lazy(() => import('./pages/ConfigPanel').then((m) => ({ default: m.ConfigPanelPage })));
const ApiAccessPage = lazy(() => import('./pages/ApiAccessPage').then((m) => ({ default: m.ApiAccessPage })));
const VersionManagementPage = lazy(() => import('./pages/VersionManagementPage').then((m) => ({ default: m.VersionManagementPage })));
const OAuthManagementPage = lazy(() => import('./pages/ManagementPages').then((m) => ({ default: m.OAuthManagementPage })));
const AuthFileManagementPage = lazy(() => import('./pages/AuthFileManagementPage').then((m) => ({ default: m.AuthFileManagementPage })));
const QuotaPage = lazy(() => import('./pages/QuotaPage').then((m) => ({ default: m.QuotaPage })));
const AgentsPage = lazy(() => import('./pages/AgentsPage').then((m) => ({ default: m.AgentsPage })));
const AccountSwitchPage = lazy(() => import('./pages/AccountSwitchPage').then((m) => ({ default: m.AccountSwitchPage })));
const AgentUsagePage = lazy(() => import('./pages/AgentUsagePage').then((m) => ({ default: m.AgentUsagePage })));
const RankingPage = lazy(() => import('./pages/ranking/RankingPage').then((m) => ({ default: m.RankingPage })));
const EasyModePage = lazy(() => import('./pages/EasyModePage').then((m) => ({ default: m.EasyModePage })));
const UsageRecordsPage = lazy(() => import('./pages/UsageRecordsPage').then((m) => ({ default: m.UsageRecordsPage })));
const RoutingPage = lazy(() => import('./pages/routing/RoutingPage').then((m) => ({ default: m.RoutingPage })));
const PluginsPage = lazy(() => import('./pages/PluginsPage').then((m) => ({ default: m.PluginsPage })));
const McpSkillsPage = lazy(() => import('./pages/McpSkillsPage').then((m) => ({ default: m.McpSkillsPage })));
const AntigravityManagePage = lazy(() => import('./pages/AntigravityManagePage').then((m) => ({ default: m.AntigravityManagePage })));
const PluginResourcePage = lazy(() => import('./pages/PluginResourcePage').then((m) => ({ default: m.PluginResourcePage })));
const ConfigManagementPage = lazy(() => import('./pages/configManagement/ConfigManagementPage'));

const pages = [
  {
    id: 'easy',
    labelKey: 'app.nav.easy',
    icon: House,
    component: HomePage,
  },
  {
    id: 'home',
    labelKey: 'app.nav.home',
    icon: House,
    component: HomePage,
  },
  {
    id: 'api',
    labelKey: 'app.nav.api',
    icon: Network,
    component: ApiAccessPage,
  },
  {
    id: 'oauth',
    labelKey: 'app.nav.oauth',
    icon: LogIn,
    component: OAuthManagementPage,
  },
  {
    id: 'auth-files',
    labelKey: 'app.nav.authFiles',
    icon: FileKey,
    component: AuthFileManagementPage,
  },
  {
    id: 'quota',
    labelKey: 'app.nav.quota',
    icon: Gauge,
    component: QuotaPage,
  },
  {
    id: 'routing',
    labelKey: 'app.nav.routing',
    icon: GitBranch,
    component: RoutingPage,
  },
  {
    id: 'agents',
    labelKey: 'app.nav.agents',
    icon: Bot,
    component: AgentsPage,
  },
  {
    id: 'account-switching',
    labelKey: 'app.nav.accountSwitching',
    icon: ArrowLeftRight,
    component: AccountSwitchPage,
  },
  {
    id: 'usage-records',
    labelKey: 'app.nav.usageRecords',
    icon: History,
    component: UsageRecordsPage,
  },
  {
    id: 'agent-usage',
    labelKey: 'app.nav.agentUsage',
    icon: Activity,
    component: AgentUsagePage,
  },
  {
    id: 'ranking',
    labelKey: 'app.nav.ranking',
    icon: Trophy,
    component: RankingPage,
  },
  {
    id: 'config',
    labelKey: 'app.nav.config',
    icon: Settings,
    component: ConfigPanelPage,
  },
  {
    id: 'config-management',
    labelKey: 'app.nav.configManagement',
    icon: FileSliders,
    component: null,
  },
  {
    id: 'versions',
    labelKey: 'app.nav.versions',
    icon: PackageOpen,
    component: VersionManagementPage,
  },
  {
    id: 'plugins',
    labelKey: 'app.nav.plugins',
    icon: Puzzle,
    component: PluginsPage,
  },
  {
    id: 'mcp-skills',
    labelKey: 'app.nav.mcpSkills',
    icon: Blocks,
    component: McpSkillsPage,
  },
  {
    id: 'antigravity-manage',
    labelKey: 'app.nav.antigravityManage',
    icon: Orbit,
    component: AntigravityManagePage,
  },
] as const;

type PageId = (typeof pages)[number]['id'];
type AppPageId = PageId | `/plugin-pages/${string}`;

const HUB_ICONS: Partial<Record<SidebarHubId, LucideIcon>> = {
  access: Cable,
  credentials: KeyRound,
  agents: Bot,
  usage: ChartColumn,
};

type WindowsClosePrompt = {
  resolvingAction: WindowsCloseAction | null;
  rememberChoice: boolean;
  error: string | null;
};

function HomePage() {
  return <KernelPage view="home" />;
}

function App({ initialConnection, browserMockEnabled = false }: { initialConnection?: CpaConnection; browserMockEnabled?: boolean }) {
  const { t } = useI18n();
  const [connection, setConnection] = useState(initialConnection);
  const [connectionDraft, setConnectionDraft] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (initialConnection) return;
    let cancelled = false;
    void getCpaConnection().then(next => { if (!cancelled) setConnection(next); })
      .catch(() => { if (!cancelled) setFailed(true); });
    return () => { cancelled = true; };
  }, [attempt, initialConnection]);
  const openConnection = (endpoint = '') => setConnectionDraft(endpoint);
  const closeConnection = () => setConnectionDraft(null);

  return (
    <WindowFrame>
      {!connection ? (
        <main className="cpa-remote-workspace">
          <p role={failed ? 'alert' : 'status'}>{t(failed ? 'remote.error.unknown' : 'remote.loading')}</p>
          {failed ? <button type="button" className="secondary-button" onClick={() => { setFailed(false); setAttempt(value => value + 1); }}>{t('remote.retry')}</button> : null}
        </main>
      ) : (
        <ConfirmationProvider>
          <AppUpdateProvider enabled={!connection.remoteActive}>
            <CoreRuntimeProvider targetRevision={connection.remoteActive ? connection.revision : undefined}>
              <CoreUpdateProvider enabled={!connection.remoteActive}>
                <CpaWorkspaceTarget connection={connection} openConnection={openConnection} onChange={setConnection}>
                  {switcher => <AppContent connection={connection} switcher={switcher} browserMockEnabled={browserMockEnabled} openConnection={openConnection} />}
                </CpaWorkspaceTarget>
              </CoreUpdateProvider>
            </CoreRuntimeProvider>
          </AppUpdateProvider>
        </ConfirmationProvider>
      )}
      {connection && !connection.remoteActive ? <LocalWindowClose /> : null}
      {connection && connectionDraft !== null ? (
        <CpaConnectionDialog initialEndpoint={connectionDraft} connection={connection} close={closeConnection} onChange={setConnection} />
      ) : null}
    </WindowFrame>
  );
}

function AppContent({ connection, switcher, browserMockEnabled, openConnection }: { connection: CpaConnection; switcher: React.ReactNode; browserMockEnabled: boolean; openConnection: (endpoint?: string) => void }) {
  const remote = connection.remoteActive;
  const { locale, setLocale, t } = useI18n();
  const { info: appUpdateInfo, hasUpdate, processing: appUpdateProcessing } = useAppUpdate();
  const { latest: coreLatest, hasUpdate: coreHasUpdate } = useCoreUpdate();
  const [active, setActive] = useState<AppPageId>('home');
  const [sidebarRailCollapsed, setSidebarRailCollapsed] = useState<boolean>(
    readSidebarRailCollapsed,
  );
  const [sidebarViewport, setSidebarViewport] = useState<'wide' | 'rail' | 'compact'>(() => {
    if (typeof window === 'undefined' || !window.matchMedia) return 'wide';
    if (window.matchMedia('(max-width: 900px)').matches) return 'compact';
    if (window.matchMedia('(max-width: 1100px)').matches) return 'rail';
    return 'wide';
  });
  const isDrawerMode = sidebarViewport === 'compact';
  const isRailMode =
    sidebarViewport === 'rail' || (sidebarViewport === 'wide' && sidebarRailCollapsed);
  const [mobileDrawerOpen, setMobileDrawerOpen] = useState(false);
  const sidebarRef = useRef<HTMLElement>(null);
  const drawerTriggerRef = useRef<HTMLButtonElement>(null);
  const [railTooltip, setRailTooltip] = useState<{
    targetId: string;
    label: string;
    meta?: string;
    top: number;
  } | null>(null);
  const [railFlyout, setRailFlyout] = useState<{
    id: SidebarHubId;
    anchorTop: number;
    top: number;
    pinned: boolean;
  } | null>(null);
  const railFlyoutRef = useRef<HTMLDivElement>(null);
  const railFlyoutTriggerRef = useRef<HTMLButtonElement | null>(null);
  const railFlyoutCloseTimerRef = useRef<number | null>(null);
  const workspaceRef = useRef<HTMLDivElement>(null);
  const [agentUsageInterval, setAgentUsageInterval] = useState<AgentUsageRefreshInterval>(loadAgentUsageRefreshInterval);
  const [agentUsageNoticeDismissed, setAgentUsageNoticeDismissed] = useState<boolean>(isAgentUsageAutoSyncNoticeDismissed);

  useEffect(() => usagePreferences.subscribe(() => {
    setAgentUsageInterval(loadAgentUsageRefreshInterval());
    setAgentUsageNoticeDismissed(isAgentUsageAutoSyncNoticeDismissed());
  }), []);

  useEffect(() => {
    if (typeof window === 'undefined' || !window.matchMedia) return undefined;
    const compactQuery = window.matchMedia('(max-width: 900px)');
    const railQuery = window.matchMedia('(max-width: 1100px)');
    const update = () => {
      const next = compactQuery.matches ? 'compact' : railQuery.matches ? 'rail' : 'wide';
      setSidebarViewport(next);
      if (next === 'compact') setRailTooltip(null);
      else setMobileDrawerOpen(false);
    };
    update();
    compactQuery.addEventListener('change', update);
    railQuery.addEventListener('change', update);
    return () => {
      compactQuery.removeEventListener('change', update);
      railQuery.removeEventListener('change', update);
    };
  }, []);

  const isMac = useMemo(() => {
    if (typeof navigator === 'undefined') return false;
    return /(Mac|iPhone|iPod|iPad)/i.test(navigator.platform || navigator.userAgent || '');
  }, []);
  const sidebarShortcutLabel = isMac ? '⌘B' : 'Ctrl+B';
  const paletteShortcutLabel = isMac ? '⌘K' : 'Ctrl+K';
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [coreActionBusy, setCoreActionBusy] = useState(false);

  useEffect(() => {
    const handlePaletteKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      if (event.altKey || event.shiftKey || !(event.ctrlKey || event.metaKey)) return;
      if (event.key.toLowerCase() !== 'k') return;
      event.preventDefault();
      setCommandPaletteOpen((current) => !current);
    };
    window.addEventListener('keydown', handlePaletteKeyDown);
    return () => window.removeEventListener('keydown', handlePaletteKeyDown);
  }, []);

  const cancelRailFlyoutClose = useCallback(() => {
    if (railFlyoutCloseTimerRef.current !== null) {
      window.clearTimeout(railFlyoutCloseTimerRef.current);
      railFlyoutCloseTimerRef.current = null;
    }
  }, []);

  const closeRailFlyout = useCallback((restoreFocus = false) => {
    cancelRailFlyoutClose();
    setRailFlyout(null);
    if (restoreFocus) {
      window.requestAnimationFrame(() => railFlyoutTriggerRef.current?.focus({ preventScroll: true }));
    }
  }, [cancelRailFlyoutClose]);

  const scheduleRailFlyoutClose = useCallback(() => {
    cancelRailFlyoutClose();
    railFlyoutCloseTimerRef.current = window.setTimeout(() => {
      railFlyoutCloseTimerRef.current = null;
      setRailFlyout((current) => (current && !current.pinned ? null : current));
    }, 150);
  }, [cancelRailFlyoutClose]);

  const openRailFlyout = useCallback((trigger: HTMLButtonElement, id: SidebarHubId, pinned: boolean) => {
    cancelRailFlyoutClose();
    setRailTooltip(null);
    railFlyoutTriggerRef.current = trigger;
    const anchorTop = trigger.getBoundingClientRect().top;
    setRailFlyout((current) => ({
      id,
      anchorTop,
      top: Math.max(12, anchorTop - 6),
      pinned: pinned || (current?.id === id ? current.pinned : false),
    }));
  }, [cancelRailFlyoutClose]);

  const hideRailTooltip = useCallback(() => setRailTooltip(null), []);
  const showRailTooltip = useCallback(
    (event: SyntheticEvent<HTMLElement>, targetId: string, label: string, meta?: string) => {
      cancelRailFlyoutClose();
      setRailFlyout(null);
      const rect = event.currentTarget.getBoundingClientRect();
      setRailTooltip({
        targetId,
        label,
        meta,
        top: Math.max(24, Math.min(window.innerHeight - 24, rect.top + rect.height / 2)),
      });
    },
    [cancelRailFlyoutClose],
  );

  useEffect(() => {
    if (!isRailMode) {
      closeRailFlyout();
      setRailTooltip(null);
    }
  }, [isRailMode, closeRailFlyout]);

  useEffect(() => () => cancelRailFlyoutClose(), [cancelRailFlyoutClose]);

  const toggleSidebarRail = useCallback(() => {
    setRailTooltip(null);
    closeRailFlyout();
    if (isDrawerMode) {
      setMobileDrawerOpen((current) => !current);
      return;
    }
    if (sidebarViewport === 'rail') return;
    setSidebarRailCollapsed((current) => {
      const next = !current;
      writeSidebarRailCollapsed(next);
      return next;
    });
  }, [isDrawerMode, sidebarViewport, closeRailFlyout]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.altKey || event.shiftKey || !(event.ctrlKey || event.metaKey)) return;
      if (event.key.toLowerCase() !== 'b') return;
      const target = event.target as HTMLElement | null;
      if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.tagName === 'SELECT' || target.isContentEditable)) {
        return;
      }
      event.preventDefault();
      toggleSidebarRail();
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [toggleSidebarRail]);
  useLayoutEffect(() => {
    // Reset only committed page changes, before the destination is painted.
    workspaceRef.current?.scrollTo({ top: 0, left: 0, behavior: 'instant' });
  }, [active]);
  const [languageMenuOpen, setLanguageMenuOpen] = useState(false);
  const [theme, setTheme] = useThemePreference();
  const [themeMenuOpen, setThemeMenuOpen] = useState(false);
  const [privacyMode, setPrivacyMode] = usePrivacyMode();
  const languageMenuRef = useRef<HTMLDivElement>(null);
  const languageButtonRef = useRef<HTMLButtonElement>(null);
  const { status, publishStatus } = useCoreRuntime();
  const coreReady = remote || Boolean(status?.ready);
  const startupFailure = !remote && status?.installed && !status.running && !status.starting && status.recovery?.phase === 'failed'
    && status.recovery.attempt === 0 ? status.recovery.detail : '';
  const [dismissedFailure, setDismissedFailure] = useState('');
  useEffect(() => { if (!startupFailure) setDismissedFailure(''); }, [startupFailure]);

  const runCorePaletteAction = useCallback(async (action: 'start' | 'restart' | 'stop') => {
    if (coreActionBusy || remote) return;
    setCoreActionBusy(true);
    try {
      const next = action === 'start'
        ? await startCoreProcess()
        : action === 'restart'
          ? await restartCoreProcess()
          : await stopCoreProcess();
      publishStatus(next);
    } catch (error) {
      publishGlobalNotice(String(error), 'error');
    } finally {
      setCoreActionBusy(false);
    }
  }, [coreActionBusy, publishStatus, remote]);
  useCredentialSignInWatch(coreReady, remote ? connection.revision : undefined);
  const signInAlerts = useSignInAlerts();
  const [authFilesNavIntent, setAuthFilesNavIntent] = useState<{
    key: number;
    provider?: string;
    focusAlerts?: boolean;
  }>({ key: 0 });
  const [pluginsNavIntent, setPluginsNavIntent] = useState<{
    key: number;
    tab?: PluginPageTab;
  }>({ key: 0 });
  const [navElement, setNavElement] = useState<HTMLElement | null>(null);
  const { entries: pluginEntries, plugins: installedPluginList, fetched: pluginEntriesFetched, pluginUpdates } = usePluginNavEntries(coreReady, remote ? connection.revision : undefined);
  const pluginEntry = findPluginNavEntry(pluginEntries, active);
  const configManagementAvailable = hasBackend() || browserMockEnabled;
  const navPages = pages.filter(
    (page) =>
      page.id !== 'easy' &&
      (page.id !== 'config-management' || configManagementAvailable) &&
      (page.id !== 'account-switching' || ACCOUNT_SWITCHING_ENTRY_VISIBLE),
  );
  type NavPage = (typeof navPages)[number];
  const hubEntries = SIDEBAR_HUBS.map((hub) => ({
    hub,
    pages: hub.pageIds
      .map((id) => navPages.find((page) => page.id === id))
      .filter((page): page is NavPage => Boolean(page)),
  })).filter((entry) => entry.pages.length > 0);
  const activeHubId = findHubForPage(active)?.id;
  const [expandedHubIds, setExpandedHubIds] = useState<Set<SidebarHubId>>(
    readSidebarExpandedHubs,
  );
  useEffect(() => {
    if (!activeHubId) return;
    const hub = SIDEBAR_HUBS.find((item) => item.id === activeHubId);
    if (!hub || hub.pageIds.length <= 1) return;
    setExpandedHubIds((current) => {
      if (current.has(activeHubId)) return current;
      const next = new Set(current);
      next.add(activeHubId);
      writeSidebarExpandedHubs(next);
      return next;
    });
  }, [activeHubId]);
  const [pluginReload, setPluginReload] = useState(0);
  const pluginChildActive = pluginEntries.some((entry) => entry.route === active);
  const [pluginNavExpanded, setPluginNavExpanded] = useState<boolean>(
    readSidebarPluginNavExpanded,
  );
  const togglePluginNavExpanded = useCallback(() => {
    setPluginNavExpanded((current) => {
      const next = !current;
      writeSidebarPluginNavExpanded(next);
      return next;
    });
  }, []);
  useEffect(() => {
    if (!pluginChildActive) return;
    setPluginNavExpanded((current) => {
      if (current) return current;
      writeSidebarPluginNavExpanded(true);
      return true;
    });
  }, [pluginChildActive]);
  const pluginNavOpen = pluginEntries.length > 0 && pluginNavExpanded;
  const pluginNavLayout: PluginNavLayout = pluginNavOpen ? 'expanded' : 'collapsed';
  // The top bar's nav row scrolls sideways on phones: keep the active item inside it.
  useLayoutEffect(() => {
    const row = navElement?.querySelector<HTMLElement>('button.active');
    if (!navElement || !row) return;
    const box = navElement.getBoundingClientRect();
    const rect = row.getBoundingClientRect();
    // Line the item up with the row's start, where the row's scroll snapping puts it anyway.
    if (rect.left < box.left || rect.right > box.right) navElement.scrollLeft += rect.left - box.left;
    if (rect.top < box.top) navElement.scrollTop += rect.top - box.top;
    else if (rect.bottom > box.bottom) navElement.scrollTop += rect.bottom - box.bottom;
  }, [navElement, active, pluginEntries.length, pluginNavOpen]);
  const activePage = pages.find((page) => page.id === active);
  const ActivePage = activePage?.component;
  const selectedLanguage = languageOptions.find((option) => option.value === locale)
    ?? languageOptions[0];
  const availableUpdateLabel = [
    hasUpdate
      ? t('appUpdate.badgeAvailable', { version: appUpdateInfo?.latestVersion ?? '' })
      : '',
    coreHasUpdate
      ? `${t('kernel.versions.coreCardTitle')}: ${t('kernel.update.available')} ${coreLatest?.version ?? ''}`.trim()
      : '',
  ].filter(Boolean).join(' · ');
  const wasCoreReadyRef = useRef(coreReady);
  useEffect(() => {
    const lostCore = wasCoreReadyRef.current && !coreReady;
    wasCoreReadyRef.current = coreReady;
    if (!canOpenAppPage(active, coreReady)) {
      if (lostCore) {
        publishGlobalNotice({ key: 'ui.ux.coreStoppedRedirect' }, 'warn');
      }
      setActive('home');
    }
  }, [active, coreReady, remote]);

  useEffect(() => {
    if (status !== null && !status.ready) void closePluginWebview().catch(() => undefined);
  }, [status]);

  useEffect(() => {
    if (pluginEntriesFetched && isPluginRoute(active) && !pluginEntry) {
      setActive('plugins');
    }
  }, [active, pluginEntry, pluginEntriesFetched]);

  useEffect(() => {
    if (!languageMenuOpen) return undefined;
    const unregisterOverlay = registerOverlay({
      kind: 'listbox',
      element: () => languageMenuRef.current?.querySelector<HTMLElement>('#sidebar-language-list') ?? null,
      onEscape: () => {
        setLanguageMenuOpen(false);
        languageButtonRef.current?.focus();
      },
    });
    const closeFromOutside = (event: PointerEvent) => {
      if (!languageMenuRef.current?.contains(event.target as Node)) {
        setLanguageMenuOpen(false);
      }
    };
    document.addEventListener('pointerdown', closeFromOutside);
    return () => {
      unregisterOverlay();
      document.removeEventListener('pointerdown', closeFromOutside);
    };
  }, [languageMenuOpen]);

  const handleLanguageListKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const options = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="option"]'));
    if (!options.length) return;
    const current = options.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home'
      ? 0
      : event.key === 'End'
        ? options.length - 1
        : event.key === 'ArrowDown'
          ? (Math.max(current, -1) + 1) % options.length
          : (current <= 0 ? options.length : current) - 1;
    event.preventDefault();
    options[next]?.focus();
  };

  const closeMobileDrawer = useCallback((restoreFocus = false) => {
    setMobileDrawerOpen(false);
    setLanguageMenuOpen(false);
    setThemeMenuOpen(false);
    if (restoreFocus) {
      window.requestAnimationFrame(() => drawerTriggerRef.current?.focus({ preventScroll: true }));
    }
  }, []);

  useEffect(() => {
    if (!isDrawerMode || !mobileDrawerOpen) return undefined;
    const frame = window.requestAnimationFrame(() => {
      const target = sidebarRef.current?.querySelector<HTMLElement>('button.active, .sidebar-drawer-close');
      target?.focus({ preventScroll: true });
    });
    const unregisterOverlay = registerOverlay({
      kind: 'modal',
      element: () => sidebarRef.current,
      onEscape: () => closeMobileDrawer(true),
    });
    return () => {
      window.cancelAnimationFrame(frame);
      unregisterOverlay();
    };
  }, [isDrawerMode, mobileDrawerOpen, closeMobileDrawer]);

  useLayoutEffect(() => {
    if (!railFlyout || !railFlyoutRef.current) return;
    const height = railFlyoutRef.current.getBoundingClientRect().height;
    const clampedTop = clampCoord(railFlyout.anchorTop - 6, height, window.innerHeight, 12);
    if (Math.abs(clampedTop - railFlyout.top) > 1) {
      setRailFlyout((current) => (current && current.id === railFlyout.id ? { ...current, top: clampedTop } : current));
    }
  }, [railFlyout?.id, railFlyout?.anchorTop, railFlyout?.top, pluginEntries.length]);

  useEffect(() => {
    if (!railFlyout) return undefined;
    const unregisterOverlay = registerOverlay({
      kind: 'menu',
      element: () => railFlyoutRef.current,
      onEscape: () => closeRailFlyout(true),
    });
    const closeFromOutside = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (railFlyoutRef.current?.contains(target) || railFlyoutTriggerRef.current?.contains(target)) return;
      closeRailFlyout();
    };
    const closeOnLayoutShift = () => closeRailFlyout();
    document.addEventListener('pointerdown', closeFromOutside);
    window.addEventListener('resize', closeOnLayoutShift);
    navElement?.addEventListener('scroll', closeOnLayoutShift, { passive: true });
    return () => {
      unregisterOverlay();
      document.removeEventListener('pointerdown', closeFromOutside);
      window.removeEventListener('resize', closeOnLayoutShift);
      navElement?.removeEventListener('scroll', closeOnLayoutShift);
    };
  }, [railFlyout, closeRailFlyout, navElement]);

  const handleRailFlyoutKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'ArrowLeft') {
      event.preventDefault();
      closeRailFlyout(true);
      return;
    }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'));
    if (!items.length) return;
    const current = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home'
      ? 0
      : event.key === 'End'
        ? items.length - 1
        : event.key === 'ArrowDown'
          ? (Math.max(current, -1) + 1) % items.length
          : (current <= 0 ? items.length : current) - 1;
    event.preventDefault();
    items[next]?.focus();
  };

  const select = useCallback((pageId: AppPageId, options?: { preservePluginsIntent?: boolean }) => {
    if (
      (pageId === 'config-management' && !configManagementAvailable) ||
      (pageId === 'account-switching' && !ACCOUNT_SWITCHING_ENTRY_VISIBLE) ||
      !canOpenAppPage(pageId, coreReady)
    ) {
      return;
    }
    closeRailFlyout();
    setRailTooltip(null);
    setMobileDrawerOpen(false);
    if (pageId === 'plugins' && !options?.preservePluginsIntent) {
      setPluginsNavIntent((prev) => (prev.tab ? { key: prev.key + 1 } : prev));
    }
    if (pageId !== active) requestAppNavigation(() => setActive(pageId));
    else if (isPluginRoute(pageId)) setPluginReload((value) => value + 1);
  }, [active, coreReady, configManagementAvailable, closeRailFlyout]);

  const openSettingsCategoryFromPalette = useCallback((category: SettingsCategory) => {
    try {
      window.sessionStorage.setItem('cpa-gui.config-initial-subpage', category);
    } catch {
      /* ignore storage failures */
    }
    if (active === 'config') {
      window.dispatchEvent(new CustomEvent('cpa:config-subpage', { detail: category }));
      return;
    }
    select('config');
  }, [active, select]);

  const openAgentUsageStorage = useCallback(() => {
    dismissAgentUsageAutoSyncNotice();
    try {
      window.sessionStorage.setItem('cpa-gui.agent-usage-initial-tab', 'storage');
    } catch {
      /* ignore storage failures */
    }
    if (active === 'agent-usage') {
      window.dispatchEvent(new CustomEvent('cpa:agent-usage-tab', { detail: 'storage' }));
      return;
    }
    select('agent-usage');
  }, [active, select]);

  const disableAgentUsageAutoSync = useCallback(() => {
    saveAgentUsageRefreshInterval(0);
    dismissAgentUsageAutoSyncNotice();
    publishGlobalNotice(t('usage.agentUsage.autoSyncNotice.disabledToast'), 'success');
  }, [t]);

  const showAgentUsageAutoSyncNotice = !remote
    && !connection.remoteSelected
    && !connection.needsRepair
    && active !== 'easy'
    && shouldShowGlobalAgentUsageAutoSyncNotice(agentUsageInterval, agentUsageNoticeDismissed);

  const commandPalettePages = useMemo(() => (
    navPages.map((page) => {
      const hub = findHubForPage(page.id);
      const hubLabel = hub?.labelKey ? t(hub.labelKey) : undefined;
      return {
        id: page.id,
        label: t(page.labelKey),
        hubLabel,
        icon: page.icon,
        locked: !canOpenAppPage(page.id, coreReady),
        active: active === page.id,
      };
    })
  ), [active, coreReady, navPages, t]);

  useEffect(() => {
    const handleNavigate = (event: Event) => {
      const customEvent = event as CustomEvent<
        AppPageId | { page: AppPageId; provider?: string; focusAlerts?: boolean; tab?: PluginPageTab }
      >;
      const detail = customEvent.detail;
      if (!detail) return;
      if (typeof detail === 'string') {
        if (detail === 'auth-files') {
          setAuthFilesNavIntent((prev) => ({ key: prev.key + 1 }));
        } else if (detail === 'plugins') {
          setPluginsNavIntent((prev) => ({ key: prev.key + 1 }));
        }
        select(detail);
      } else if (detail.page) {
        if (detail.page === 'auth-files') {
          setAuthFilesNavIntent((prev) => ({
            key: prev.key + 1,
            provider: detail.provider,
            focusAlerts: detail.focusAlerts,
          }));
        } else if (detail.page === 'plugins') {
          setPluginsNavIntent((prev) => ({
            key: prev.key + 1,
            tab: detail.tab,
          }));
        }
        select(detail.page, { preservePluginsIntent: detail.page === 'plugins' });
      }
    };
    window.addEventListener('app:navigate', handleNavigate);
    return () => window.removeEventListener('app:navigate', handleNavigate);
  }, [select]);

  const openContact = async () => {
    try {
      await openExternalUrl({
        url: locale === 'zh-CN' ? QQ_CONTACT_URL : DISCORD_SERVER_URL,
      });
    } catch (error) {
      console.error('Failed to open the contact link', error);
    }
  };

  const pageIndicator = (pageId: string) => {
    const state =
      pageId === 'versions'
        ? appUpdateIndicatorState(hasUpdate, coreHasUpdate, appUpdateProcessing)
        : pageId === 'plugins'
          ? pluginUpdateIndicatorState(pluginUpdates)
          : pageId === 'auth-files' && signInAlerts.length > 0
            ? 'attention'
            : null;
    const pluginUpdateCount = Object.keys(pluginUpdates).length;
    const label =
      state === 'processing'
        ? t('appUpdate.progressTitle')
        : pageId === 'auth-files'
          ? t('authFiles.signIn.badge', { count: signInAlerts.length })
          : pageId === 'plugins'
            ? pluginUpdateCount > 0
              ? `${t('plugins.updateAvailable')} (${pluginUpdateCount})`
              : ''
            : availableUpdateLabel;
    return { state, label };
  };

  // The dot is decorative for assistive tech: rows keep their plain label as accessible
  // name, and the dot's meaning is appended to the row's title instead.
  const renderIndicator = (indicator: ReturnType<typeof pageIndicator>) =>
    indicator.state ? (
      <i className={`nav-update-indicator ${indicator.state}`} aria-hidden="true" />
    ) : null;

  const rowTitle = (label: string, lockedHint?: string, indicator?: ReturnType<typeof pageIndicator>) =>
    isRailMode
      ? undefined
      : lockedHint
        ? `${label} — ${lockedHint}`
        : indicator?.state && indicator.label
          ? `${label} · ${indicator.label}`
          : label;

  const railTooltipHandlers = (targetId: string, label: string, meta?: string) =>
    isRailMode
      ? {
          onMouseEnter: (event: SyntheticEvent<HTMLElement>) => showRailTooltip(event, targetId, label, meta),
          onMouseLeave: hideRailTooltip,
          onFocus: (event: SyntheticEvent<HTMLElement>) => showRailTooltip(event, targetId, label, meta),
          onBlur: hideRailTooltip,
        }
      : {};

  const navigateToPage = (pageId: NavPage['id']) => {
    hideRailTooltip();
    if (pageId === 'auth-files') {
      setAuthFilesNavIntent((prev) => ({
        key: prev.key + 1,
        provider: undefined,
        focusAlerts: false,
      }));
    }
    select(pageId);
  };

  const focusFirstFlyoutItem = () => {
    window.requestAnimationFrame(() => {
      railFlyoutRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus();
    });
  };

  const renderNavPageRow = (page: NavPage, extraClass?: string) => {
    const Icon = page.icon;
    const hasPluginChildren = page.id === 'plugins' && pluginEntries.length > 0;
    const inlinePluginNavOpen = !isRailMode && pluginNavOpen;
    const pluginFlyoutOpen = isRailMode && hasPluginChildren && railFlyout?.id === 'plugins';
    const isActive =
      page.id === active || (hasPluginChildren && !inlinePluginNavOpen && pluginChildActive);
    const locked = !canOpenAppPage(page.id, coreReady);
    const labelText = t(page.labelKey);
    const lockedHint = locked ? t('app.nav.lockedHint') : undefined;
    const directHint = page.id === 'account-switching' ? t('ui.ux.navDirectHint') : undefined;
    const indicator = pageIndicator(page.id);
    const metaHint = lockedHint ?? (indicator.state ? indicator.label : directHint);
    const usePluginRailFlyout = isRailMode && hasPluginChildren && !locked;
    const row = (
      <button
        key={page.id}
        type="button"
        className={[
          extraClass ?? '',
          isActive ? 'active' : '',
          pluginFlyoutOpen ? 'flyout-open' : '',
          locked ? 'locked' : '',
        ].filter(Boolean).join(' ')}
        aria-current={page.id === active ? 'page' : undefined}
        aria-haspopup={usePluginRailFlyout ? 'menu' : undefined}
        aria-expanded={usePluginRailFlyout ? pluginFlyoutOpen : undefined}
        aria-controls={pluginFlyoutOpen ? 'nav-rail-flyout' : undefined}
        disabled={locked}
        title={
          isRailMode
            ? undefined
            : directHint && !lockedHint
              ? `${labelText} — ${directHint}`
              : rowTitle(labelText, lockedHint, indicator)
        }
        onClick={() => {
          if (hasPluginChildren && !isRailMode && page.id === active) {
            hideRailTooltip();
            togglePluginNavExpanded();
            return;
          }
          navigateToPage(page.id);
        }}
        {...(usePluginRailFlyout
          ? {
              onMouseEnter: (event: SyntheticEvent<HTMLButtonElement>) => openRailFlyout(event.currentTarget, 'plugins', false),
              onMouseLeave: scheduleRailFlyoutClose,
              onFocus: (event: SyntheticEvent<HTMLElement>) => {
                if (railFlyout?.id !== 'plugins') showRailTooltip(event, `nav-${page.id}`, labelText, metaHint);
              },
              onBlur: hideRailTooltip,
              onKeyDown: (event: ReactKeyboardEvent<HTMLButtonElement>) => {
                if (event.key !== 'ArrowRight') return;
                event.preventDefault();
                openRailFlyout(event.currentTarget, 'plugins', true);
                focusFirstFlyoutItem();
              },
            }
          : railTooltipHandlers(`nav-${page.id}`, labelText, metaHint))}
      >
        <Icon size={16} strokeWidth={1.75} aria-hidden="true" />
        <span>{labelText}</span>
        {locked ? (
          <Lock size={12} strokeWidth={1.75} className="nav-lock-icon" aria-hidden="true" />
        ) : (
          renderIndicator(indicator)
        )}
      </button>
    );
    if (!hasPluginChildren) return row;
    return (
      <Fragment key={page.id}>
        <div className="nav-plugin-parent">
          {row}
          <button
            type="button"
            className="nav-plugin-toggle"
            aria-expanded={inlinePluginNavOpen}
            aria-controls={PLUGIN_CHILDREN_ID}
            aria-label={t('app.nav.pluginPages')}
            onClick={togglePluginNavExpanded}
          >
            <ChevronRight size={14} strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>
        {inlinePluginNavOpen ? (
          <Suspense fallback={null}>
            <PluginNavChildren
              entries={pluginEntries}
              active={active}
              locked={!coreReady}
              onSelect={(route) => select(route as AppPageId)}
            />
          </Suspense>
        ) : null}
      </Fragment>
    );
  };

  const renderHub = ({ hub, pages: hubPages }: (typeof hubEntries)[number]) => {
    if (hubPages.length === 1 || !hub.labelKey) return renderNavPageRow(hubPages[0]);
    const HubIcon = HUB_ICONS[hub.id] ?? hubPages[0].icon;
    const label = t(hub.labelKey);
    const hasActiveChild = hub.id === activeHubId;
    const locked = hubPages.every((page) => !canOpenAppPage(page.id, coreReady));
    const inlineExpanded = !isRailMode && !locked && expandedHubIds.has(hub.id);
    const hubFlyoutOpen = isRailMode && !locked && railFlyout?.id === hub.id;
    const lockedHint = locked ? t('app.nav.lockedHint') : undefined;
    const indicator = inlineExpanded
      ? undefined
      : hubPages.map((page) => pageIndicator(page.id)).find((item) => item.state);
    const childrenId = `nav-hub-children-${hub.id}`;
    const tooltipMeta = lockedHint ?? hubPages.map((page) => t(page.labelKey)).join(' · ');
    return (
      <Fragment key={hub.id}>
        <button
          type="button"
          className={[
            'nav-hub-toggle',
            hasActiveChild ? 'has-active-child' : '',
            hasActiveChild && !inlineExpanded ? 'active' : '',
            hubFlyoutOpen ? 'flyout-open' : '',
            locked ? 'locked' : '',
          ]
            .filter(Boolean)
            .join(' ')}
          data-nav-hub={hub.id}
          aria-haspopup={isRailMode ? 'menu' : undefined}
          aria-expanded={isRailMode ? hubFlyoutOpen : inlineExpanded}
          aria-controls={isRailMode ? (hubFlyoutOpen ? 'nav-rail-flyout' : undefined) : (inlineExpanded ? childrenId : undefined)}
          disabled={locked}
          title={rowTitle(label, lockedHint, indicator)}
          onClick={(event) => {
            hideRailTooltip();
            if (isRailMode) {
              if (hubFlyoutOpen && railFlyout?.pinned) {
                closeRailFlyout();
              } else {
                openRailFlyout(event.currentTarget, hub.id, true);
              }
              return;
            }
            if (inlineExpanded) {
              setExpandedHubIds((current) => {
                if (!current.has(hub.id)) return current;
                const next = new Set(current);
                next.delete(hub.id);
                writeSidebarExpandedHubs(next);
                return next;
              });
              return;
            }
            setExpandedHubIds((current) => {
              if (current.has(hub.id)) return current;
              const next = new Set(current);
              next.add(hub.id);
              writeSidebarExpandedHubs(next);
              return next;
            });
          }}
          {...(isRailMode && !locked
            ? {
                onMouseEnter: (event: SyntheticEvent<HTMLButtonElement>) => openRailFlyout(event.currentTarget, hub.id, false),
                onMouseLeave: scheduleRailFlyoutClose,
                onFocus: (event: SyntheticEvent<HTMLElement>) => {
                  if (railFlyout?.id !== hub.id) showRailTooltip(event, `hub-${hub.id}`, label, tooltipMeta);
                },
                onBlur: hideRailTooltip,
                onKeyDown: (event: ReactKeyboardEvent<HTMLButtonElement>) => {
                  if (event.key !== 'ArrowRight') return;
                  event.preventDefault();
                  openRailFlyout(event.currentTarget, hub.id, true);
                  focusFirstFlyoutItem();
                },
              }
            : railTooltipHandlers(`hub-${hub.id}`, label, tooltipMeta))}
        >
          <HubIcon size={16} strokeWidth={1.75} aria-hidden="true" />
          <span>{label}</span>
          {locked ? (
            <Lock size={12} strokeWidth={1.75} className="nav-lock-icon" aria-hidden="true" />
          ) : (
            <>
              {indicator ? renderIndicator(indicator) : null}
              <ChevronRight size={13} strokeWidth={2} className="nav-hub-chevron" aria-hidden="true" />
            </>
          )}
        </button>
        {inlineExpanded ? (
          <div id={childrenId} className="nav-hub-children" role="group" aria-label={label} data-nav-hub-children={hub.id}>
            {hubPages.map((page) => renderNavPageRow(page, 'nav-hub-entry'))}
          </div>
        ) : null}
      </Fragment>
    );
  };

  const renderRailFlyout = () => {
    if (!isRailMode || !railFlyout) return null;
    if (railFlyout.id === 'plugins') {
      if (pluginEntries.length === 0) return null;
      const pluginsPage = navPages.find((page) => page.id === 'plugins');
      if (!pluginsPage) return null;
      const pluginsLabel = t(pluginsPage.labelKey);
      const pluginsIndicator = pageIndicator('plugins');
      const sortedPlugins = orderPluginNavEntries(pluginEntries, readPluginNavOrder());
      const pluginsLocked = !canOpenAppPage('plugins', coreReady);
      return (
        <div
          id="nav-rail-flyout"
          ref={railFlyoutRef}
          className="nav-rail-flyout"
          data-rail-flyout="plugins"
          style={{ top: railFlyout.top }}
          onMouseEnter={cancelRailFlyoutClose}
          onMouseLeave={scheduleRailFlyoutClose}
        >
          <div
            className="nav-rail-flyout-panel"
            data-theme-surface="overlay"
            role="menu"
            aria-label={pluginsLabel}
            onKeyDown={handleRailFlyoutKeyDown}
          >
            <div className="nav-rail-flyout-title">{pluginsLabel}</div>
            <button
              type="button"
              role="menuitem"
              className={['nav-rail-flyout-item', active === 'plugins' ? 'active' : '', pluginsLocked ? 'locked' : ''].filter(Boolean).join(' ')}
              disabled={pluginsLocked}
              onClick={() => navigateToPage('plugins')}
            >
              <Puzzle size={15} strokeWidth={1.75} aria-hidden="true" />
              <span>{pluginsLabel}</span>
              {pluginsLocked ? (
                <Lock size={12} strokeWidth={1.75} className="nav-lock-icon" aria-hidden="true" />
              ) : (
                renderIndicator(pluginsIndicator)
              )}
            </button>
            <div className="nav-rail-flyout-divider" role="separator" />
            {sortedPlugins.map((entry) => {
              const entryActive = entry.route === active;
              const entryLocked = !coreReady;
              return (
                <button
                  key={entry.route}
                  type="button"
                  role="menuitem"
                  className={['nav-rail-flyout-item', entryActive ? 'active' : '', entryLocked ? 'locked' : ''].filter(Boolean).join(' ')}
                  data-plugin-route={entry.route}
                  disabled={entryLocked}
                  title={entryLocked ? t('app.nav.lockedHint') : entry.description}
                  onClick={() => select(entry.route as AppPageId)}
                >
                  <PluginNavIcon logo={entry.pluginLogo} locked={entryLocked} size={15} />
                  <span>{entry.label}</span>
                  {entryLocked ? <Lock size={12} strokeWidth={1.75} className="nav-lock-icon" aria-hidden="true" /> : null}
                </button>
              );
            })}
          </div>
        </div>
      );
    }

    const entry = hubEntries.find((item) => item.hub.id === railFlyout.id && item.pages.length > 1 && item.hub.labelKey);
    if (!entry || !entry.hub.labelKey) return null;
    const hubLabel = t(entry.hub.labelKey);
    return (
      <div
        id="nav-rail-flyout"
        ref={railFlyoutRef}
        className="nav-rail-flyout"
        data-rail-flyout={entry.hub.id}
        style={{ top: railFlyout.top }}
        onMouseEnter={cancelRailFlyoutClose}
        onMouseLeave={scheduleRailFlyoutClose}
      >
        <div
          className="nav-rail-flyout-panel"
          data-theme-surface="overlay"
          role="menu"
          aria-label={hubLabel}
          onKeyDown={handleRailFlyoutKeyDown}
        >
          <div className="nav-rail-flyout-title">{hubLabel}</div>
          {entry.pages.map((page) => {
            const Icon = page.icon;
            const isPageActive = page.id === active;
            const pageLocked = !canOpenAppPage(page.id, coreReady);
            const indicator = pageIndicator(page.id);
            return (
              <button
                key={page.id}
                type="button"
                role="menuitem"
                className={['nav-rail-flyout-item', isPageActive ? 'active' : '', pageLocked ? 'locked' : ''].filter(Boolean).join(' ')}
                aria-current={isPageActive ? 'page' : undefined}
                disabled={pageLocked}
                title={pageLocked ? t('app.nav.lockedHint') : undefined}
                onClick={() => navigateToPage(page.id)}
              >
                <Icon size={15} strokeWidth={1.75} aria-hidden="true" />
                <span>{t(page.labelKey)}</span>
                {pageLocked ? (
                  <Lock size={12} strokeWidth={1.75} className="nav-lock-icon" aria-hidden="true" />
                ) : (
                  renderIndicator(indicator)
                )}
              </button>
            );
          })}
        </div>
      </div>
    );
  };

  const mainHubEntries = hubEntries.filter((entry) => !entry.hub.footer);
  const footerHubEntries = hubEntries.filter((entry) => entry.hub.footer);
  const sidebarToggleLabel = t(sidebarRailCollapsed ? 'app.nav.sidebarExpand' : 'app.nav.sidebarCollapse');
  const currentPageLabel = pluginEntry
    ? pluginEntry.label
    : activePage
      ? t(activePage.labelKey)
      : 'EasyCLIProxyAPI';
  const hasAnyNavIndicator = Boolean(
    hasUpdate || coreHasUpdate || Object.keys(pluginUpdates).length > 0 || signInAlerts.length > 0,
  );
  const sidebarHiddenInDrawer = isDrawerMode && !mobileDrawerOpen;

  return (
    <>
      <div
        className={[
          'app-shell',
          active === 'easy' ? 'app-shell-easy-mode' : '',
          sidebarRailCollapsed ? 'app-shell-sidebar-collapsed' : '',
          isDrawerMode && mobileDrawerOpen ? 'app-shell-drawer-open' : '',
        ]
          .filter(Boolean)
          .join(' ')}
      >
        {active !== 'easy' ? (
          <>
          <header className="mobile-topbar">
            <button
              ref={drawerTriggerRef}
              type="button"
              className="icon-button quiet sidebar-drawer-trigger"
              aria-label={t('ui.nav.openMenu')}
              aria-expanded={mobileDrawerOpen}
              aria-controls="app-sidebar"
              onClick={() => setMobileDrawerOpen(true)}
            >
              <Menu size={18} strokeWidth={1.9} aria-hidden="true" />
              {hasAnyNavIndicator ? <i className="mobile-topbar-indicator" aria-hidden="true" /> : null}
            </button>
            <img src={appLogo} alt="" className="brand-mark mobile-topbar-logo" />
            <span className="mobile-topbar-title">{currentPageLabel}</span>
            <button
              type="button"
              className="icon-button quiet small-button mobile-palette-trigger"
              aria-label={t('ui.palette.triggerLabel', { shortcut: paletteShortcutLabel })}
              title={t('ui.palette.triggerLabel', { shortcut: paletteShortcutLabel })}
              onClick={() => setCommandPaletteOpen(true)}
            >
              <Search size={16} strokeWidth={1.9} aria-hidden="true" />
            </button>
          </header>
          {isDrawerMode && mobileDrawerOpen ? (
            <div
              className="sidebar-drawer-backdrop"
              aria-hidden="true"
              onClick={() => closeMobileDrawer(true)}
            />
          ) : null}
          <aside
            id="app-sidebar"
            ref={sidebarRef}
            className="sidebar"
            aria-hidden={sidebarHiddenInDrawer || undefined}
            inert={sidebarHiddenInDrawer ? true : undefined}
          >
            <div className="sidebar-header">
              <div className="sidebar-brand" title="EasyCLIProxyAPI">
                <img src={appLogo} alt="" className="brand-mark brand-logo" />
                <div className="sidebar-brand-text">
                  <strong>EasyCLIProxyAPI</strong>
                </div>
              </div>
              <button
                type="button"
                className="icon-button quiet tiny-button sidebar-palette-trigger"
                aria-label={t('ui.palette.triggerLabel', { shortcut: paletteShortcutLabel })}
                title={t('ui.palette.triggerLabel', { shortcut: paletteShortcutLabel })}
                onClick={() => {
                  hideRailTooltip();
                  setMobileDrawerOpen(false);
                  setCommandPaletteOpen(true);
                }}
              >
                <Search size={13} strokeWidth={1.9} aria-hidden="true" />
              </button>
              <button
                type="button"
                className="icon-button quiet sidebar-drawer-close"
                aria-label={t('ui.nav.closeMenu')}
                onClick={() => closeMobileDrawer(true)}
              >
                <X size={16} strokeWidth={2} aria-hidden="true" />
              </button>
            </div>

            {switcher}

            <nav
              ref={setNavElement}
              className="nav-section"
              aria-label={t('app.navigation')}
              data-plugin-layout={pluginEntries.length ? pluginNavLayout : undefined}
            >
              {mainHubEntries.map(renderHub)}
              {footerHubEntries.length > 0 ? (
                <>
                  <div className="nav-section-divider" aria-hidden="true" />
                  {footerHubEntries.map(renderHub)}
                </>
              ) : null}
            </nav>

            <div className="sidebar-bottom">
              <div className="sidebar-links">
                <button
                  type="button"
                  className="sidebar-link sidebar-easy-entry"
                  title={isRailMode ? undefined : t('app.nav.easy')}
                  onClick={() => {
                    hideRailTooltip();
                    select('easy');
                  }}
                  {...railTooltipHandlers('footer-easy', t('app.nav.easy'))}
                >
                  <Sprout size={14} strokeWidth={1.75} aria-hidden="true" />
                  <span>{t('app.nav.easy')}</span>
                </button>
                <button
                  type="button"
                  className="sidebar-link sidebar-contact"
                  title={isRailMode ? undefined : t('app.contact.title')}
                  onClick={() => void openContact()}
                  {...railTooltipHandlers('footer-contact', t('app.contact.label'))}
                >
                  <MessageCircle size={14} strokeWidth={1.75} aria-hidden="true" />
                  <span>{t('app.contact.label')}</span>
                </button>
                {isWebUi() || browserMockEnabled ? (
                  <Suspense fallback={null}>
                    <WebAccountControls isRailMode={isRailMode} railTooltipHandlers={railTooltipHandlers} />
                  </Suspense>
                ) : null}
              </div>

              <div className="sidebar-utility">
                <div ref={languageMenuRef} className="sidebar-language">
                  <button
                    ref={languageButtonRef}
                    type="button"
                    className="sidebar-language-trigger"
                    aria-label={t('app.language')}
                    title={t('app.language')}
                    aria-haspopup="listbox"
                    aria-expanded={languageMenuOpen}
                    aria-controls="sidebar-language-list"
                    onClick={() => { setThemeMenuOpen(false); setLanguageMenuOpen((open) => !open); }}
                    onKeyDown={(event) => {
                      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
                      event.preventDefault();
                      setThemeMenuOpen(false);
                      setLanguageMenuOpen(true);
                      window.requestAnimationFrame(() => {
                        const options = languageMenuRef.current?.querySelectorAll<HTMLButtonElement>('[role="option"]');
                        options?.[event.key === 'ArrowUp' ? options.length - 1 : 0]?.focus();
                      });
                    }}
                  >
                    <Languages size={15} strokeWidth={1.75} aria-hidden="true" />
                    <span lang={selectedLanguage.value}>{selectedLanguage.nativeLabel}</span>
                    <ChevronsUpDown size={12} strokeWidth={1.75} aria-hidden="true" />
                  </button>
                  {languageMenuOpen ? (
                    <div
                      id="sidebar-language-list"
                      className="sidebar-language-list"
                      data-theme-surface="overlay"
                      role="listbox"
                      aria-label={t('app.language')}
                      onKeyDown={handleLanguageListKeyDown}
                    >
                      {languageOptions.map((option) => {
                        const selected = option.value === locale;
                        return (
                          <button
                            key={option.value}
                            type="button"
                            className={selected ? 'selected' : ''}
                            role="option"
                            aria-selected={selected}
                            onClick={() => {
                              setLocale(option.value);
                              setLanguageMenuOpen(false);
                              window.requestAnimationFrame(() => languageButtonRef.current?.focus());
                            }}
                          >
                            <span lang={option.value}>{option.nativeLabel}</span>
                            {selected ? <Check size={14} strokeWidth={2} aria-hidden="true" /> : null}
                          </button>
                        );
                      })}
                    </div>
                  ) : null}
                </div>

                <div className="sidebar-utility-actions">
                <button
                  type="button"
                  className={`sidebar-privacy-toggle${privacyMode ? ' active' : ''}`}
                  aria-pressed={privacyMode}
                  aria-label={t('app.privacy.label')}
                  title={t(privacyMode ? 'app.privacy.disable' : 'app.privacy.enable')}
                  onClick={() => setPrivacyMode(!privacyMode)}
                >
                  {privacyMode
                    ? <EyeOff size={14} strokeWidth={1.75} aria-hidden="true" />
                    : <Eye size={14} strokeWidth={1.75} aria-hidden="true" />}
                </button>
                <ThemeSelector value={theme} onChange={setTheme} open={themeMenuOpen}
                  onOpenChange={(open) => { setThemeMenuOpen(open); if (open) setLanguageMenuOpen(false); }} />
                </div>
              </div>
            </div>
          </aside>
          <button
            type="button"
            className="sidebar-rail-toggle sidebar-toggle-floating"
            aria-label={`${sidebarToggleLabel} (${sidebarShortcutLabel})`}
            aria-pressed={sidebarRailCollapsed}
            onClick={toggleSidebarRail}
            onMouseEnter={(event) => showRailTooltip(event, 'sidebar-toggle', sidebarToggleLabel, sidebarShortcutLabel)}
            onMouseLeave={hideRailTooltip}
            onFocus={(event) => showRailTooltip(event, 'sidebar-toggle', sidebarToggleLabel, sidebarShortcutLabel)}
            onBlur={hideRailTooltip}
          >
            {sidebarRailCollapsed
              ? <ChevronRight size={14} strokeWidth={2} aria-hidden="true" />
              : <ChevronLeft size={14} strokeWidth={2} aria-hidden="true" />}
          </button>
          {renderRailFlyout()}
          {railTooltip && !railFlyout ? (
            <div
              className="nav-tooltip"
              role="tooltip"
              style={{ top: railTooltip.top }}
            >
              <span className="nav-tooltip-label">{railTooltip.label}</span>
              {railTooltip.meta ? <span className="nav-tooltip-meta">{railTooltip.meta}</span> : null}
            </div>
          ) : null}
          </>
        ) : null}

        <div id="app-workspace" className="workspace" ref={workspaceRef} data-overlay-scrollbars>
          <main className="content" key={`${connection.remoteActive}:${connection.revision}`}>
            {showAgentUsageAutoSyncNotice ? (
              <Notice
                tone="warn"
                variant="box"
                className="app-agent-auto-sync-notice"
                title={t('usage.agentUsage.autoSyncNotice.title')}
                onDismiss={dismissAgentUsageAutoSyncNotice}
                action={(
                  <div className="app-agent-auto-sync-notice-actions">
                    <button type="button" className="primary-button compact-button" onClick={disableAgentUsageAutoSync}>
                      {t('usage.agentUsage.autoSyncNotice.disable')}
                    </button>
                    <button type="button" className="secondary-button compact-button" onClick={openAgentUsageStorage}>
                      {t('usage.agentUsage.autoSyncNotice.openSettings')}
                    </button>
                  </div>
                )}
              >
                <p>{t('usage.agentUsage.autoSyncNotice.globalBody', { interval: t(AGENT_USAGE_INTERVAL_LABEL_KEYS[agentUsageInterval]) })}</p>
              </Notice>
            ) : null}
            <Suspense fallback={<PageLoadingSkeleton label={t('common.loading')} />}>
              {active === 'config-management' && configManagementAvailable ? (
                <ConfigManagementPage revision={connection.revision} remote={remote || connection.remoteSelected || connection.needsRepair} preview={browserMockEnabled}
                  reconnect={() => openConnection(connection.endpoint ?? '')} />
              ) : connection.needsRepair ? <p role="alert">{t('remote.error.profileInvalid')}</p> : !canOpenAppPage(active, coreReady) ? (
                <CoreLockedPage />
              ) : pluginEntry ? (
                <PluginResourcePage key={pluginEntry.route} entry={pluginEntry} reloadToken={pluginReload} />
              ) : ActivePage ? (
                active === 'easy' ? (
                  <EasyModePage
                    onExit={() => select('home')}
                    theme={theme}
                    setTheme={setTheme}
                    locale={locale}
                    setLocale={setLocale}
                  />
                ) : active === 'auth-files' ? (
                  <AuthFileManagementPage
                    key={`${authFilesNavIntent.key}:${authFilesNavIntent.provider ?? 'all'}:${authFilesNavIntent.focusAlerts ? 'problem' : 'all'}`}
                    initialProvider={authFilesNavIntent.provider}
                    initialStatusFilter={authFilesNavIntent.focusAlerts ? 'problem' : undefined}
                    onOpenSignIn={() => select('oauth')}
                  />
                ) : active === 'account-switching' ? (
                  <AccountSwitchPage remoteCpaActive={remote} />
                ) : active === 'versions' ? (
                  <VersionManagementPage />
                ) : active === 'plugins' ? (
                  <PluginsPage
                    key={`${pluginsNavIntent.key}:${pluginsNavIntent.tab ?? 'installed'}`}
                    initialTab={pluginsNavIntent.tab}
                    discoveredPlugins={installedPluginList}
                    discoveredUpdates={pluginUpdates}
                    onPluginUpdatesResolved={forgetUpdatedPlugins}
                  />
                ) : (
                  <ActivePage />
                )
              ) : null}
            </Suspense>
          </main>
        </div>
      </div>

      <WorkspaceScrollbars viewportRef={workspaceRef} viewportId="app-workspace" />
      {commandPaletteOpen ? (
        <Suspense fallback={null}>
          <CommandPalette
            open={commandPaletteOpen}
            onClose={() => setCommandPaletteOpen(false)}
            pages={commandPalettePages}
            pluginEntries={pluginEntries}
            activeRoute={active}
            coreReady={coreReady}
            coreRunning={Boolean(status?.running)}
            coreBusy={coreActionBusy || Boolean(status?.starting)}
            remoteActive={remote}
            privacyEnabled={privacyMode}
            onSelectRoute={(route) => select(route as AppPageId)}
            onOpenSettingsCategory={openSettingsCategoryFromPalette}
            onStartCore={() => void runCorePaletteAction('start')}
            onRestartCore={() => void runCorePaletteAction('restart')}
            onStopCore={() => void runCorePaletteAction('stop')}
            onTogglePrivacy={() => setPrivacyMode(!privacyMode)}
            onOpenTargetModal={hasBackend() || browserMockEnabled ? () => openConnection(connection.endpoint ?? '') : undefined}
          />
        </Suspense>
      ) : null}
      <GlobalNoticeViewport />
      {startupFailure && startupFailure !== dismissedFailure && (
        <Dialog alert title={t('kernel.startup.failed')} onClose={() => setDismissedFailure(startupFailure)}
          tone="danger" scrollable actions={<>
            {!isWebUi() && hasBackend() && <button type="button" className="secondary-button"
              onClick={() => void openCoreConfigDirectory().catch(error => publishGlobalNotice(String(error), 'error'))}>
              {t('kernel.startup.folder')}
            </button>}
            <button type="button" className="primary-button" onClick={() => {
              setDismissedFailure(startupFailure);
              select('config-management');
            }}>{t('app.nav.configManagement')}</button>
          </>}>
          <p style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{startupFailure}</p>
        </Dialog>
      )}
      <AppUpdateDialog />
      {isWebUi() ? (
        <Suspense fallback={null}>
          <ServerPathPickerHost />
        </Suspense>
      ) : null}
    </>
  );
}

function LocalWindowClose() {
  const { t } = useI18n();
  const [windowsClosePrompt, setWindowsClosePrompt] = useState<WindowsClosePrompt | null>(null);
  useEffect(() => {
    let disposed = false;
    let stopListening: (() => void) | undefined;

    const handleWindowsCloseRequest = async () => {
      try {
        const settings = await getGuiSettings();
        if (settings.closeBehavior !== 'ask') {
          await resolveWindowsCloseRequest(settings.closeBehavior, false);
          return;
        }
      } catch (error) {
        console.error('Failed to read close behavior settings', error);
      }

      setWindowsClosePrompt((current) =>
        current ?? {
          resolvingAction: null,
          rememberChoice: false,
          error: null,
        },
      );
    };

    void onWindowsCloseRequested(() => {
      void handleWindowsCloseRequest();
    })
      .then((stop) => {
        if (disposed) {
          stop();
        } else {
          stopListening = stop;
        }
      })
      .catch((error) => {
        console.error('Failed to listen for Windows close confirmation events', error);
      });

    return () => {
      disposed = true;
      stopListening?.();
    };
  }, []);

  const resolveWindowsCloseRequest = async (
    action: WindowsCloseAction,
    remember = windowsClosePrompt?.rememberChoice ?? false,
  ) => {
    setWindowsClosePrompt((current) =>
      current
        ? {
            ...current,
            resolvingAction: action,
            error: null,
          }
        : current,
    );

    try {
      await resolveWindowsCloseRequestCommand({ action, remember });
      setWindowsClosePrompt(null);
    } catch (error) {
      setWindowsClosePrompt((current) =>
        current
          ? {
              ...current,
              resolvingAction: null,
              error: error instanceof Error ? error.message : String(error),
            }
          : {
              resolvingAction: null,
              rememberChoice: false,
              error: error instanceof Error ? error.message : String(error),
            },
      );
    }
  };

  return (
    <>
      {windowsClosePrompt ? (
        <Dialog
          alert
          className="close-dialog"
          backdropClassName="close-dialog-backdrop"
          tabIndex={-1}
          labelledBy="close-dialog-title"
          describedBy="close-dialog-description"
          onClose={() => setWindowsClosePrompt(null)}
          closeDisabled={Boolean(windowsClosePrompt.resolvingAction)}
        >
          <button
            type="button"
            className="icon-button quiet ghost small-button close-dialog-dismiss"
            aria-label={t('common.cancel')}
            title={t('common.cancel')}
            disabled={windowsClosePrompt.resolvingAction !== null}
            onClick={() => setWindowsClosePrompt(null)}
          >
            <X size={17} aria-hidden="true" />
          </button>
          <div className="close-dialog-heading">
            <h2 id="close-dialog-title">{t('app.close.title')}</h2>
          </div>
          <p id="close-dialog-description">
            {t('app.close.description')}
          </p>
          {windowsClosePrompt.error ? (
            <MessageNotice message={windowsClosePrompt.error} onDismiss={() => setWindowsClosePrompt(current => current ? { ...current, error: null } : current)} />
          ) : null}
          <label className="close-dialog-remember">
            <Switch checked={windowsClosePrompt.rememberChoice} disabled={windowsClosePrompt.resolvingAction !== null} onChange={(event) => {
                const rememberChoice = event.currentTarget.checked;
                setWindowsClosePrompt((current) =>
                  current ? { ...current, rememberChoice } : current,
                );
              }} />
            <span>{t('app.close.remember')}</span>
          </label>
          <div className="close-dialog-actions">
            <button
              type="button"
              className="close-choice-button primary-button"
              disabled={windowsClosePrompt.resolvingAction !== null}
              onClick={() => void resolveWindowsCloseRequest('minimize-to-tray')}
            >
              <span>
                {windowsClosePrompt.resolvingAction === 'minimize-to-tray'
                  ? t('app.close.minimizing')
                  : t('app.close.minimize')}
              </span>
            </button>
            <button
              type="button"
              className="close-choice-button danger-button"
              disabled={windowsClosePrompt.resolvingAction !== null}
              onClick={() => void resolveWindowsCloseRequest('exit')}
            >
              <span>
                {windowsClosePrompt.resolvingAction === 'exit'
                  ? t('app.close.exiting')
                  : t('app.close.exit')}
              </span>
            </button>
          </div>
        </Dialog>
      ) : null}
    </>
  );
}

function CoreLockedPage() {
  const { t } = useI18n();
  return (
    <section className="page core-locked-page">
      <EmptyState
        variant="box"
        icon={<ServerCog size={26} />}
        title={t('app.coreRequired.title')}
        action={(
          <button
            type="button"
            className="primary-button compact-button"
            onClick={() => window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'home' }))}
          >
            {t('ui.ux.coreLockedGoHome')}
          </button>
        )}
      >
        {t('ui.ux.coreLockedDescription')}
      </EmptyState>
    </section>
  );
}

export default App;
