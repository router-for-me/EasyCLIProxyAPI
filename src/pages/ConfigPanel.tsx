import { FormEvent, lazy, Suspense, useEffect, useMemo, useRef, useState } from 'react';
import { AlertCircle, ArrowRight, Check, ChevronRight, Clock3, FolderOpen, LockKeyhole, Network, RefreshCw, Route } from 'lucide-react';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { PageHeader } from '../components/PageHeader';
import { SearchInput } from '../components/SearchInput';
import { SegmentedControl } from '../components/SegmentedControl';
import { SettingsHelp } from '../components/SettingsHelp';
import { Switch } from '../components/Switch';
import { Tabs } from '../components/Tabs';
import { TemplateConfigSection, type TemplateConfigSectionHandle } from '../components/TemplateConfigSection';
import { useConfirmation } from '../components/ConfirmationDialog';
import { CoolingToggle } from '../components/settings/CoolingToggle';
import { FloatingNotice, MessageNotice, useAppNotice } from '../appNotice';
import { useCoreRuntime } from '../coreRuntime';
import { useI18n } from '../i18n';
import { templateMessages, templateText } from '../i18n/templateConfig';
import { APP_NAVIGATION_REQUEST_EVENT, type AppNavigationRequest } from '../navigation';
import { openExternalUrl } from '../services/appSettings';
import { webUiManagementUrl } from '../services/clientAccess';
import { restartCoreProcess } from '../services/coreLifecycle';
import {
  getCoreConfigSettings, getCoreTlsSettings, openCoreLogsDirectory,
  saveCoreLoggingSettings as saveCoreLoggingSettingsCommand, saveCoreProxySettings, saveCoreTlsSettings,
  saveNetworkEndpointSettings as saveNetworkEndpointSettingsCommand, saveRetrySettings as saveRetrySettingsCommand,
  saveSessionRoutingSettings as saveSessionRoutingSettingsCommand, setCoreManagementSecretKey, setCoreRoutingStrategy,
  type CoreConfigSettings, type CoreTlsSettings,
} from '../services/coreSettings';
import { onConfigFilesChanged } from '../services/events';
import { managementApi } from '../services/managementApi';
import { hasWebServerNetworkSettings, open, useRuntimeCapabilities, useWebAuthStatus, webServer, type WebUiNetworkSettings } from '../services/platform';
import { selectedRemoteEndpoint } from '../services/remoteCpa';
import { applyReverseProxyConfig, getReverseProxyState, reverseProxyPathErrors, type ReverseProxyConfig, type ReverseProxyPathField, type ReverseProxyState } from '../services/reverseProxy';
import { allSettingsTemplateGroups, getLanIpv4, resolveReverseProxySaveConfig, settingsCategories, settingsMessages, settingsTemplateGroups, takeRequestedSettingField, type SettingsCategory } from '../services/settingsNavigation';
import { getExtendedCoreConfig, readTemplatePath, saveExtendedCoreConfig } from '../services/templateConfig';
import { pollWhileActive } from '../services/windowActivity';
import type { SensitiveWordsPageHandle } from './SensitiveWordsPage';
import { ApiKeySection } from './configPanel/ApiKeySection';
import type { LoggingDraftState } from './configPanel/DiagnosticsSubpage';
import { GeneralServiceCards } from './configPanel/GeneralServiceCards';
import { DirtyActions, formatStickySummary, NativeSkeleton, STICKY_MULTI_LABELS } from './configPanel/SettingsPrimitives';
import '../styles/config-settings.css';
import '../styles/config-page.css';
import '../styles/thinking-aliases.css';
import '../styles/responsive-settings.css';

const SensitiveWordsPage = lazy(() => import('./SensitiveWordsPage').then((m) => ({ default: m.SensitiveWordsPage })));
const ThinkingAliasesPage = lazy(() => import('./ThinkingAliasesPage').then((m) => ({ default: m.ThinkingAliasesPage })));
const DiagnosticsSubpage = lazy(() => import('./configPanel/DiagnosticsSubpage').then((m) => ({ default: m.DiagnosticsSubpage })));
const SoftwareSubpage = lazy(() => import('./configPanel/SoftwareSubpage').then((m) => ({ default: m.SoftwareSubpage })));

type ConfigAction = 'add-key' | 'update-key' | 'delete-key' | 'management-secret' | 'outbound-proxy' | 'github-token' | 'logging' | 'open-logs' | 'routing' | 'network' | 'webui-network' | 'webui-password' | 'retry' | 'tls' | null;
type ConfigSubpage = SettingsCategory;
type SettingDestination = { category: ConfigSubpage; target: string; field?: string };
type SettingSearchEntry = SettingDestination & { title: string; context: string; keywords: string };
type DraftRefreshMode = 'replace' | 'preserve';
const NET_FIELDS = ['port', 'host', 'sessionAffinity', 'sessionTtl', 'disableCooling', 'requestRetry', 'maxRetryCredentials', 'maxRetryInterval', 'streamingBootstrapRetries'] as const;
const RETRY_NET_FIELDS = ['disableCooling', 'requestRetry', 'maxRetryCredentials', 'maxRetryInterval', 'streamingBootstrapRetries'] as const;
type NetworkDraftField = (typeof NET_FIELDS)[number];
type NetDraftState = { port: string; host: string; sessionAffinity: boolean; sessionTtl: string; disableCooling: boolean; requestRetry: string; maxRetryCredentials: string; maxRetryInterval: string; streamingBootstrapRetries: string };
type ReverseProxyFieldError = Partial<Record<'listenHost' | 'listenPort' | 'targetPort' | 'certPath' | 'keyPath', string>>;

const DEFAULT_NET_DRAFT: NetDraftState = { port: '8317', host: '127.0.0.1', sessionAffinity: false, sessionTtl: '', disableCooling: true, requestRetry: '3', maxRetryCredentials: '0', maxRetryInterval: '30', streamingBootstrapRetries: '0' };
const DEFAULT_LOG_DRAFT: LoggingDraftState = { debug: false, commercialMode: false, loggingToFile: false, logsMaxTotalSize: '0', errorLogsMaxFiles: '10', usageStatistics: true, redisUsageRetention: '3600' };
const DEFAULT_REVERSE_PROXY_DRAFT: ReverseProxyConfig = { enabled: false, listenHost: '0.0.0.0', listenPort: 443, targetPort: 8317, certPath: '', keyPath: '' };
const ROUTING_OPTIONS = [
  { value: 'round-robin', labelKey: 'config.routing.roundRobin' },
  { value: 'weighted-round-robin', labelKey: 'config.routing.roundRobin' },
  { value: 'fill-first', labelKey: 'config.routing.fillFirst' },
] as const;
const SESSION_TTL_PATTERN = /^(\d+(?:\.\d+)?(?:ms|s|m|h))+$/;

const isValidPort = (value: number) => Number.isInteger(value) && value >= 1 && value <= 65535;
const isInvalidListenHost = (value: string) => /[\s/\\]|^[^:]+:\d+$/.test(value);
const normalizePortDigits = (raw: string) => raw.replace(/[０-９]/g, (ch) => String.fromCharCode(ch.charCodeAt(0) - 0xfee0)).replace(/\D/g, '').slice(0, 5);
const cleanNetDirty = () => Object.fromEntries(NET_FIELDS.map((k) => [k, false])) as Record<NetworkDraftField, boolean>;

const netDraftFromSettings = (r: CoreConfigSettings): NetDraftState => ({
  port: String(r.port), host: r.host, sessionAffinity: r.routingSessionAffinity, sessionTtl: r.routingSessionAffinityTtl,
  disableCooling: r.disableCooling, requestRetry: String(r.requestRetry), maxRetryCredentials: String(r.maxRetryCredentials),
  maxRetryInterval: String(r.maxRetryInterval), streamingBootstrapRetries: String(r.streamingBootstrapRetries),
});
const logDraftFromSettings = (r: CoreConfigSettings): LoggingDraftState => ({
  debug: r.debug, commercialMode: r.commercialMode, loggingToFile: r.loggingToFile,
  logsMaxTotalSize: String(r.logsMaxTotalSizeMb), errorLogsMaxFiles: String(r.errorLogsMaxFiles),
  usageStatistics: r.usageStatisticsEnabled, redisUsageRetention: String(r.redisUsageQueueRetentionSeconds),
});

export function ConfigPanelPage() {
  const { t, locale } = useI18n();
  const external = Boolean(selectedRemoteEndpoint());
  const capabilities = useRuntimeCapabilities();
  const webAuthStatus = useWebAuthStatus();
  const webUiNetworkSupported = hasWebServerNetworkSettings();
  const webUiPasswordSupported = webUiNetworkSupported && webAuthStatus.authRequired;
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const { status: coreStatus, publishStatus, refreshStatus } = useCoreRuntime();

  const [settings, setSettings] = useState<CoreConfigSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState('');
  const [busyAction, setBusyAction] = useState<ConfigAction>(null);
  const [serverLogs, setServerLogs] = useState<string[] | null>(null);

  const [netDraft, setNetDraft] = useState<NetDraftState>(DEFAULT_NET_DRAFT);
  const [netErrors, setNetErrors] = useState({ host: '', port: '', sessionTtl: '', retry: '' });
  const [logDraft, setLogDraft] = useState<LoggingDraftState>(DEFAULT_LOG_DRAFT);
  const [loggingError, setLoggingError] = useState('');
  const [outboundProxyDraft, setOutboundProxyDraft] = useState<Pick<CoreConfigSettings, 'proxyUrl' | 'proxyOverride'> | null>(null);
  const [outboundProxyError, setOutboundProxyError] = useState(false);

  const [githubTokenState, setGithubTokenState] = useState<{ exists: boolean; value: string; raw: unknown } | null>(null);
  const [githubTokenLoading, setGithubTokenLoading] = useState(true);
  const [githubTokenDraft, setGithubTokenDraft] = useState('');
  const [githubTokenError, setGithubTokenError] = useState('');

  const [tlsSettings, setTlsSettings] = useState<CoreTlsSettings | null>(null);
  const [tlsSettingsLoading, setTlsSettingsLoading] = useState(true);
  const [tlsDraft, setTlsDraft] = useState({ enabled: false, cert: '', key: '' });
  const [tlsError, setTlsError] = useState('');
  const [tlsFileSelecting, setTlsFileSelecting] = useState<'cert' | 'key' | null>(null);
  const [tlsSavedStatusVisible, setTlsSavedStatusVisible] = useState(false);

  const [webUiNetwork, setWebUiNetwork] = useState<WebUiNetworkSettings | null>(null);
  const [webUiNetworkLoading, setWebUiNetworkLoading] = useState(webUiNetworkSupported);
  const [webUiDraft, setWebUiDraft] = useState({ host: '127.0.0.1', port: '9317', hostErr: '', portErr: '' });

  const [proxyState, setProxyState] = useState<ReverseProxyState | null>(null);
  const [proxyInitialLoading, setProxyInitialLoading] = useState(true);
  const [proxyAction, setProxyAction] = useState<'start' | 'stop' | 'save' | null>(null);
  const [proxyDirty, setProxyDirty] = useState(false);
  const [backendNotReady, setBackendNotReady] = useState(false);
  const [proxyFileSelecting, setProxyFileSelecting] = useState<'cert' | 'key' | null>(null);
  const [proxyDraft, setProxyDraft] = useState<ReverseProxyConfig>(DEFAULT_REVERSE_PROXY_DRAFT);
  const [listenPortInput, setListenPortInput] = useState(() => String(DEFAULT_REVERSE_PROXY_DRAFT.listenPort));
  const [targetPortInput, setTargetPortInput] = useState(() => String(DEFAULT_REVERSE_PROXY_DRAFT.targetPort));
  const [proxyLanIp, setProxyLanIp] = useState<string | null>(null);
  const [proxyFieldErrors, setProxyFieldErrors] = useState<ReverseProxyFieldError>({});

  const [activeSubpage, setActiveSubpage] = useState<ConfigSubpage>(() => {
    try {
      const initial = window.sessionStorage.getItem('cpa-gui.config-initial-subpage');
      if (initial) { window.sessionStorage.removeItem('cpa-gui.config-initial-subpage'); if (settingsCategories.some((item) => item.id === initial)) return initial as ConfigSubpage; }
    } catch {}
    return 'general';
  });
  const [settingsSearch, setSettingsSearch] = useState('');
  const [dirtyTemplateGroups, setDirtyTemplateGroups] = useState<readonly string[]>([]);
  const [sensitiveWordsDirty, setSensitiveWordsDirty] = useState(false);
  const [sensitiveWordsVisited, setSensitiveWordsVisited] = useState(false);
  const [aliasesVisited, setAliasesVisited] = useState(false);
  const [pendingDestination, setPendingDestination] = useState<SettingDestination | null>(null);
  const [savingAll, setSavingAll] = useState(false);

  const loggingFeedback = useAppNotice();
  const networkFeedback = useAppNotice();
  const webUiNetworkFeedback = useAppNotice();
  const outboundProxyFeedback = useAppNotice();
  const githubTokenFeedback = useAppNotice();
  const routingFeedback = useAppNotice();
  const retryFeedback = useAppNotice();
  const tlsFeedback = useAppNotice();
  const proxyFeedback = useAppNotice();
  const renderFeedback = (fb: ReturnType<typeof useAppNotice>, visible = true) =>
    visible ? <FloatingNotice key={fb.revision} notice={fb.notice} onDismiss={fb.clearNotice} /> : null;

  const searchRef = useRef<HTMLInputElement>(null);
  const categoryNavRef = useRef<HTMLDivElement>(null);
  const templateSectionRef = useRef<TemplateConfigSectionHandle>(null);
  const sensitiveWordsRef = useRef<SensitiveWordsPageHandle>(null);
  const netDirtyRef = useRef<Record<NetworkDraftField, boolean>>(cleanNetDirty());
  const logDirtyRef = useRef(false);
  const tlsDirtyRef = useRef(false);
  const githubTokenDirtyRef = useRef(false);
  const mountedRef = useRef(true);
  const proxyFileSelectingRef = useRef(false);
  const proxyLoadedRef = useRef(false);

  const st = (key: keyof typeof settingsMessages) => templateText(settingsMessages[key], locale);
  const searching = settingsSearch.trim().length > 0;

  const patchNet = (patch: Partial<NetDraftState>, errorPatch?: Partial<typeof netErrors>) => {
    (Object.keys(patch) as NetworkDraftField[]).forEach((k) => { netDirtyRef.current[k] = true; });
    setNetDraft((prev) => ({ ...prev, ...patch }));
    if (errorPatch) setNetErrors((prev) => ({ ...prev, ...errorPatch }));
  };
  const patchLog = (patch: Partial<LoggingDraftState>) => { logDirtyRef.current = true; setLogDraft((prev) => ({ ...prev, ...patch })); setLoggingError(''); };

  const applySettings = (result: CoreConfigSettings, mode: DraftRefreshMode = 'replace') => {
    setSettings(result);
    const [freshNet, freshLog] = [netDraftFromSettings(result), logDraftFromSettings(result)];
    if (mode === 'preserve') {
      const dirty = netDirtyRef.current;
      setNetDraft((prev) => Object.fromEntries(NET_FIELDS.map((k) => [k, dirty[k] ? prev[k] : freshNet[k]])) as NetDraftState);
      if (!logDirtyRef.current) setLogDraft(freshLog);
      return;
    }
    netDirtyRef.current = cleanNetDirty();
    logDirtyRef.current = false;
    setNetDraft(freshNet); setLogDraft(freshLog);
    setNetErrors({ host: '', port: '', sessionTtl: '', retry: '' });
    setProxyFieldErrors({}); setLoggingError('');
  };

  async function loadSettings(mode: DraftRefreshMode = 'replace') {
    if (mode === 'replace') setLoading(true);
    setLoadError('');
    try { applySettings(await getCoreConfigSettings(), mode); }
    catch (err) { setSettings(null); setLoadError(String(err)); }
    finally { setLoading(false); }
  }

  async function loadTlsSettings(mode: DraftRefreshMode = 'replace') {
    if (mode === 'replace') setTlsSettingsLoading(true);
    try {
      const result = await getCoreTlsSettings();
      if (mode === 'preserve' && tlsDirtyRef.current) return;
      setTlsSettings(result); setTlsDraft({ enabled: result.enabled, cert: result.cert, key: result.key }); setTlsError('');
    } catch (err) { setTlsSettings(null); setTlsError(String(err)); }
    finally { setTlsSettingsLoading(false); }
  }

  const readServerGitHubToken = (extended: Record<string, unknown>) => {
    const entry = readTemplatePath(extended, ['server', 'github-token']);
    return { exists: entry.exists, value: typeof entry.value === 'string' ? entry.value : '', raw: entry.value };
  };

  async function loadGithubToken(mode: DraftRefreshMode = 'replace') {
    if (mode === 'replace') setGithubTokenLoading(true);
    try {
      const tokenState = readServerGitHubToken(await getExtendedCoreConfig());
      if (!mountedRef.current) return;
      setGithubTokenState(tokenState);
      if (mode === 'preserve' && githubTokenDirtyRef.current) return;
      setGithubTokenDraft(tokenState.value);
      setGithubTokenError('');
    } catch (err) {
      if (!mountedRef.current) return;
      if (mode === 'replace') { setGithubTokenState(null); setGithubTokenError(String(err)); }
    } finally {
      if (mountedRef.current) setGithubTokenLoading(false);
    }
  }

  async function loadWebUiNetwork() {
    if (!webUiNetworkSupported) return;
    setWebUiNetworkLoading(true);
    try {
      const loaded = await webServer.getNetworkSettings();
      if (!mountedRef.current) return;
      setWebUiNetwork(loaded); setWebUiDraft({ host: loaded.savedHost, port: String(loaded.savedPort), hostErr: '', portErr: '' });
    } catch (err) { if (mountedRef.current) webUiNetworkFeedback.showNotice(String(err), 'error'); }
    finally { if (mountedRef.current) setWebUiNetworkLoading(false); }
  }

  const syncProxyPortInputs = (config: ReverseProxyConfig) => {
    setListenPortInput(config.listenPort > 0 ? String(config.listenPort) : '');
    setTargetPortInput(config.targetPort > 0 ? String(config.targetPort) : '');
  };
  const clearProxyFieldError = (field: keyof ReverseProxyFieldError) => setProxyFieldErrors((prev) => {
    if (!prev[field]) return prev;
    const next = { ...prev }; delete next[field]; return next;
  });

  const updateProxyPortInput = (field: 'listenPort' | 'targetPort', rawValue: string, composing = false) => {
    const setInput = field === 'listenPort' ? setListenPortInput : setTargetPortInput;
    if (composing) { setInput(rawValue); return; }
    const digits = normalizePortDigits(rawValue);
    setInput(digits);
    const parsed = digits ? Number.parseInt(digits, 10) : 0;
    setProxyDraft((prev) => ({ ...prev, [field]: Number.isNaN(parsed) ? 0 : parsed }));
    setProxyDirty(true); clearProxyFieldError(field);
  };

  const loadReverseProxy = async () => {
    setProxyInitialLoading(true);
    try {
      const [state, lanIp] = await Promise.all([getReverseProxyState(), getLanIpv4().catch(() => null)]);
      setProxyState(state); setProxyLanIp(lanIp);
      if (state.config) {
        setProxyDraft({ ...DEFAULT_REVERSE_PROXY_DRAFT, ...state.config });
        syncProxyPortInputs({ ...DEFAULT_REVERSE_PROXY_DRAFT, ...state.config });
      }
      setBackendNotReady(false);
    } catch { setBackendNotReady(true); } finally { setProxyInitialLoading(false); }
  };

  const validateReverseProxyDraft = (draft: ReverseProxyConfig): ReverseProxyFieldError => {
    const errors: ReverseProxyFieldError = {};
    const hostCandidate = draft.listenHost.trim().replace(/^\[|\]$/g, '');
    if (hostCandidate && isInvalidListenHost(hostCandidate)) errors.listenHost = st('reverseProxyListenHostInvalid');
    if (!isValidPort(draft.listenPort)) errors.listenPort = t('config.error.portRange');
    if (!isValidPort(draft.targetPort)) errors.targetPort = t('config.error.portRange');
    if (draft.enabled) {
      if (!draft.certPath.trim()) errors.certPath = t('config.error.reverseProxyPathsRequired');
      if (!draft.keyPath.trim()) errors.keyPath = t('config.error.reverseProxyPathsRequired');
    }
    return errors;
  };

  const proxyControlsDisabled = backendNotReady || proxyInitialLoading || proxyAction !== null || proxyFileSelecting !== null;

  const handleProxyToggle = (enabled: boolean) => {
    if (proxyControlsDisabled) return;
    setProxyDraft((prev) => ({ ...prev, enabled })); setProxyDirty(true);
    if (!enabled) setProxyFieldErrors({});
  };

  const updateProxyPath = (field: ReverseProxyPathField, value: string) => {
    if (proxyFileSelectingRef.current) return;
    setProxyDraft((prev) => ({ ...prev, [field]: value })); setProxyDirty(true);
    try { setProxyFieldErrors((prev) => ({ ...prev, [field]: validateReverseProxyDraft({ ...proxyDraft, [field]: value })[field] })); }
    catch (error) { setProxyFieldErrors((prev) => ({ ...prev, [field]: String(error) })); }
  };

  const handleProxySave = async (): Promise<boolean> => {
    if (proxyControlsDisabled || proxyFileSelectingRef.current) return false;
    const [parsedListenPort, parsedTargetPort] = [listenPortInput, targetPortInput].map((v) => Number.parseInt(normalizePortDigits(v), 10));
    const normalizedDraft: ReverseProxyConfig = {
      ...proxyDraft, listenPort: Number.isNaN(parsedListenPort) ? 0 : parsedListenPort, targetPort: Number.isNaN(parsedTargetPort) ? 0 : parsedTargetPort,
      listenHost: proxyDraft.listenHost.trim().replace(/^\[|\]$/g, '') || '0.0.0.0', certPath: proxyDraft.certPath.trim(), keyPath: proxyDraft.keyPath.trim(),
    };
    proxyFeedback.clearNotice();
    const saveConfig = resolveReverseProxySaveConfig(normalizedDraft, proxyState?.config, proxyState?.running);
    const fieldErrors = validateReverseProxyDraft(saveConfig);
    setProxyFieldErrors(fieldErrors);
    if (Object.keys(fieldErrors).length > 0) { proxyFeedback.showNotice(Object.values(fieldErrors)[0], 'error'); return false; }
    setProxyDraft(saveConfig); syncProxyPortInputs(saveConfig); setProxyAction('save');
    try {
      const state = await applyReverseProxyConfig(saveConfig);
      setProxyState(state);
      if (state.config) { setProxyDraft(state.config); syncProxyPortInputs(state.config); }
      if (saveConfig.enabled) { void loadSettings('preserve'); void refreshStatus(); }
      setBackendNotReady(false); setProxyDirty(false);
      proxyFeedback.showNotice(state.error || st('reverseProxySaved'), state.error ? 'error' : 'success');
      return !state.error;
    } catch (error) {
      setProxyFieldErrors((prev) => ({ ...prev, ...reverseProxyPathErrors(error) }));
      proxyFeedback.showNotice(String(error), 'error');
      try { setProxyState(await getReverseProxyState()); setBackendNotReady(false); } catch { setBackendNotReady(true); }
      return false;
    } finally { setProxyAction(null); }
  };

  const pickPemFile = (title: string, filterName: string, target: 'cert' | 'key') =>
    open({ multiple: false, directory: false, title, filters: [{ name: filterName, extensions: target === 'cert' ? ['pem', 'crt', 'cer'] : ['pem', 'key'] }] });

  const selectProxyFile = async (target: 'cert' | 'key') => {
    if (proxyControlsDisabled || proxyFileSelectingRef.current) return;
    proxyFileSelectingRef.current = true; setProxyFileSelecting(target);
    try {
      const selected = await pickPemFile(st(target === 'cert' ? 'reverseProxySelectCertTitle' : 'reverseProxySelectKeyTitle'), st(target === 'cert' ? 'reverseProxyCertFile' : 'reverseProxyKeyFile'), target);
      if (typeof selected !== 'string') return;
      const field = target === 'cert' ? 'certPath' : 'keyPath';
      setProxyDraft((prev) => ({ ...prev, [field]: selected })); setProxyDirty(true); clearProxyFieldError(field);
    } catch (error) {
      const message = t('config.tls.error.selectFileFailed', { error: String(error) });
      setProxyFieldErrors((prev) => ({ ...prev, [target === 'cert' ? 'certPath' : 'keyPath']: message }));
      proxyFeedback.showNotice(message, 'error');
    } finally { proxyFileSelectingRef.current = false; setProxyFileSelecting(null); }
  };

  // Lazy-load reverse proxy state on first visit to 'proxy' tab, avoiding idle IPC on mount.
  useEffect(() => {
    if (external || activeSubpage !== 'proxy' || proxyLoadedRef.current) return;
    proxyLoadedRef.current = true; void loadReverseProxy();
  }, [external, activeSubpage]);

  useEffect(() => {
    if (external || activeSubpage !== 'proxy' || proxyAction !== null || proxyInitialLoading) return;
    let disposed = false;
    const stopPolling = pollWhileActive(() => {
      void getReverseProxyState().then((state) => { if (!disposed) setProxyState(state); }).catch((error) => { if (!disposed) proxyFeedback.showNotice(String(error), 'error'); });
    }, 2000);
    return () => { disposed = true; stopPolling(); };
  }, [external, activeSubpage, proxyAction, proxyInitialLoading]);

  useEffect(() => {
    mountedRef.current = true;
    let disposed = false;
    let stop: (() => void) | null = null;
    void loadSettings(); void loadTlsSettings(); void loadGithubToken();
    if (webUiNetworkSupported) void loadWebUiNetwork();
    void onConfigFilesChanged(() => { if (!disposed) { void loadSettings('preserve'); void loadTlsSettings('preserve'); void loadGithubToken('preserve'); } }).then((u) => { if (disposed) u(); else stop = u; });
    return () => { mountedRef.current = false; disposed = true; stop?.(); };
  }, []);

  useEffect(() => {
    const [nav, tab] = [categoryNavRef.current, document.getElementById(`config-subpage-tab-${activeSubpage}`)];
    if (!nav || !tab) return;
    const reveal = () => {
      const [bounds, tabBounds] = [nav.getBoundingClientRect(), tab.getBoundingClientRect()];
      if (tabBounds.left < bounds.left) nav.scrollLeft += tabBounds.left - bounds.left;
      else if (tabBounds.right > bounds.right) nav.scrollLeft += tabBounds.right - bounds.right;
    };
    reveal();
    const observer = new ResizeObserver(reveal);
    observer.observe(nav);
    return () => observer.disconnect();
  }, [activeSubpage]);

  useEffect(() => {
    const onSlash = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey) return;
      if (e.target instanceof HTMLElement && e.target.closest('input, textarea, select, [contenteditable="true"]')) return;
      e.preventDefault(); searchRef.current?.focus(); searchRef.current?.select();
    };
    window.addEventListener('keydown', onSlash);
    return () => window.removeEventListener('keydown', onSlash);
  }, []);

  useEffect(() => {
    if (!pendingDestination) return;
    const frame = window.requestAnimationFrame(() => {
      const target = document.getElementById(pendingDestination.field ?? pendingDestination.target) ?? document.getElementById(pendingDestination.target);
      if (target) {
        const details = target.closest<HTMLDetailsElement>('.template-config-custom') ?? target.querySelector<HTMLDetailsElement>('.template-config-custom');
        if (details) details.open = true;
        target.scrollIntoView({ block: 'center', behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
        const control = target.querySelector<HTMLElement>('input:not(:disabled), select:not(:disabled), textarea:not(:disabled)') ?? target.querySelector<HTMLElement>('.template-config-custom > summary');
        (control ?? target).focus({ preventScroll: true });
      }
      setPendingDestination(null);
    });
    return () => window.cancelAnimationFrame(frame);
  }, [pendingDestination]);

  const activateConfigSubpage = (subpage: ConfigSubpage) => {
    setSettingsSearch(''); setActiveSubpage(subpage);
    if (subpage === 'sensitiveWords') setSensitiveWordsVisited(true);
    if (subpage === 'aliases') setAliasesVisited(true);
  };
  const navigateToSetting = (dest: SettingDestination) => { activateConfigSubpage(dest.category); setPendingDestination(dest); };

  useEffect(() => {
    const dest = takeRequestedSettingField();
    if (dest) navigateToSetting(dest);
    const onSub = (e: Event) => { const req = (e as CustomEvent<ConfigSubpage>).detail; if (req) activateConfigSubpage(req); };
    window.addEventListener('cpa:config-subpage', onSub);
    return () => window.removeEventListener('cpa:config-subpage', onSub);
  }, []);

  const runMutation = async (action: Exclude<ConfigAction, null>, mutation: () => Promise<CoreConfigSettings>, successMessage: string, feedback: ReturnType<typeof useAppNotice>) => {
    if (busyAction !== null) return false;
    setBusyAction(action); feedback.clearNotice();
    try {
      setSettings(await mutation()); setLoadError('');
      feedback.showNotice(successMessage, 'success');
      return true;
    } catch (error) {
      if (settings) setSettings(settings);
      feedback.showNotice({ key: 'config.error.saveFailed', variables: { error: String(error) } }, 'error');
      void loadSettings('preserve');
      return false;
    } finally { setBusyAction(null); }
  };

  const saveManagementSecret = async (secretKey: string): Promise<void> => {
    if (busyAction !== null) throw new Error(t('common.saving'));
    setBusyAction('management-secret');
    try {
      setSettings(await setCoreManagementSecretKey({ secretKey }));
      setLoadError('');
    } catch (error) {
      void loadSettings('preserve');
      throw error;
    } finally {
      setBusyAction(null);
    }
  };

  // ---------- Save handlers ----------

  const outboundProxy = outboundProxyDraft ?? settings ?? { proxyUrl: '', proxyOverride: false };
  const detectedProxyUrl = settings && !settings.proxyOverride ? settings.proxyUrl : '';
  const outboundProxyDirty = settings !== null && (outboundProxy.proxyOverride !== settings.proxyOverride || (outboundProxy.proxyOverride && outboundProxy.proxyUrl.trim() !== settings.proxyUrl));
  const outboundProxyDisabled = loading || !settings || busyAction !== null;

  const updateOutboundProxy = (draft: typeof outboundProxyDraft) => { setOutboundProxyDraft(draft); setOutboundProxyError(false); outboundProxyFeedback.clearNotice(); };

  const performSaveOutboundProxy = async (): Promise<boolean> => {
    if (outboundProxyDisabled || !outboundProxyDirty) return false;
    const proxyUrl = outboundProxy.proxyOverride ? outboundProxy.proxyUrl.trim() : '';
    if (proxyUrl && !/^(https?|socks|socks5h?):\/\//i.test(proxyUrl)) { outboundProxyFeedback.clearNotice(); setOutboundProxyError(true); return false; }
    const saved = await runMutation('outbound-proxy', () => saveCoreProxySettings(proxyUrl, outboundProxy.proxyOverride), st('outboundProxySaved'), outboundProxyFeedback);
    if (saved) setOutboundProxyDraft(null);
    return saved;
  };

  const githubTokenDirty = githubTokenState !== null && githubTokenDraft.trim() !== githubTokenState.value.trim();
  githubTokenDirtyRef.current = githubTokenDirty;
  const githubTokenDisabled = githubTokenLoading || githubTokenState === null || busyAction !== null;

  const discardGithubTokenDraft = () => {
    setGithubTokenDraft(githubTokenState?.value ?? '');
    setGithubTokenError('');
    githubTokenFeedback.clearNotice();
  };

  const saveGithubToken = async (): Promise<boolean> => {
    if (githubTokenDisabled || !githubTokenDirty || !githubTokenState) return false;
    setBusyAction('github-token');
    setGithubTokenError('');
    githubTokenFeedback.clearNotice();
    try {
      const trimmed = githubTokenDraft.trim();
      const result = await saveExtendedCoreConfig({
        changes: [{
          path: ['server', 'github-token'],
          value: trimmed,
          remove: trimmed === '',
          expected: githubTokenState.exists ? githubTokenState.raw : null,
          expectedExists: githubTokenState.exists,
        }],
      });
      const next = readServerGitHubToken(result.config);
      githubTokenDirtyRef.current = false;
      setGithubTokenState(next);
      setGithubTokenDraft(next.value);
      githubTokenFeedback.showNotice(st('githubTokenSaved'), 'success');
      return true;
    } catch (error) {
      const message = String(error);
      setGithubTokenError(message);
      githubTokenFeedback.showNotice({ key: 'config.error.saveFailed', variables: { error: message } }, 'error');
      void loadGithubToken('preserve');
      return false;
    } finally {
      setBusyAction(null);
    }
  };

  const saveCoreLoggingSettings = async (): Promise<boolean> => {
    if (!settings || busyAction !== null) return false;
    loggingFeedback.clearNotice();
    const [logsMaxTotalSizeMb, errorLogsMaxFiles, redisUsageQueueRetentionSeconds] = [Number(logDraft.logsMaxTotalSize), Number(logDraft.errorLogsMaxFiles), Number(logDraft.redisUsageRetention)];
    if (!Number.isInteger(logsMaxTotalSizeMb) || logsMaxTotalSizeMb < 0 || logsMaxTotalSizeMb > 4294967295 || !Number.isInteger(errorLogsMaxFiles) || errorLogsMaxFiles < 0 || errorLogsMaxFiles > 4294967295) {
      setLoggingError(t('config.diagnostics.error.nonNegativeInteger')); return false;
    }
    if (!Number.isInteger(redisUsageQueueRetentionSeconds) || redisUsageQueueRetentionSeconds < 1 || redisUsageQueueRetentionSeconds > 3600) {
      setLoggingError(t('config.diagnostics.error.redisRetention')); return false;
    }
    const commercialChanged = logDraft.commercialMode !== settings.commercialMode;
    setBusyAction('logging'); setLoggingError('');
    try {
      const result = await saveCoreLoggingSettingsCommand({
        expected: settings,
        settings: { debug: logDraft.debug, commercialMode: logDraft.commercialMode, loggingToFile: logDraft.loggingToFile, logsMaxTotalSizeMb, errorLogsMaxFiles, usageStatisticsEnabled: logDraft.usageStatistics, redisUsageQueueRetentionSeconds },
      });
      logDirtyRef.current = false; applySettings(result, 'preserve');
      if (commercialChanged && !selectedRemoteEndpoint() && coreStatus?.running) {
        publishStatus(await restartCoreProcess());
        loggingFeedback.showNotice({ key: 'config.diagnostics.notice.savedAndRestarted' }, 'success');
      } else loggingFeedback.showNotice({ key: 'config.diagnostics.notice.saved' }, 'success');
      return true;
    } catch (error) {
      setLoggingError(t('config.error.saveFailed', { error: String(error) })); void refreshStatus(); void loadSettings('preserve');
      return false;
    } finally { setBusyAction(null); }
  };

  const handleOpenCoreLogsDirectory = async () => {
    if (busyAction !== null) return;
    setBusyAction('open-logs');
    try {
      if (external || !capabilities.canOpenFileManager) {
        const result = await managementApi.get<{ lines: string[] }>('/observability/logs', { limit: 200 });
        if (!Array.isArray(result?.lines) || !result.lines.every((l) => typeof l === 'string')) throw new Error(t('remote.error.invalidResponse'));
        setServerLogs(result.lines);
      } else await openCoreLogsDirectory();
    } catch (error) { loggingFeedback.showNotice({ key: 'config.diagnostics.error.openLogs', variables: { error: String(error) } }, 'error'); }
    finally { setBusyAction(null); }
  };

  const openWebUi = async () => {
    try {
      const [latest, latestTls] = await Promise.all([getCoreConfigSettings(), getCoreTlsSettings()]);
      applySettings(latest, 'preserve'); setTlsSettings(latestTls);
      if (!tlsDirtyRef.current) setTlsDraft({ enabled: latestTls.enabled, cert: latestTls.cert, key: latestTls.key });
      await openExternalUrl({ url: webUiManagementUrl(latest.port, latestTls.enabled, latest.host) });
    } catch (error) { networkFeedback.showNotice({ key: 'config.webuiKey.error.openFailed', variables: { error: String(error) } }, 'error'); }
  };

  const saveTlsSettings = async (): Promise<boolean> => {
    tlsFeedback.clearNotice();
    if (tlsSettings === null || busyAction !== null) return false;
    const [cert, key] = [tlsDraft.cert.trim(), tlsDraft.key.trim()];
    if (tlsDraft.enabled && (!cert || !key)) { setTlsError(t('config.tls.error.pathsRequired')); return false; }
    setBusyAction('tls'); setTlsError(''); setTlsSavedStatusVisible(false);
    try {
      const result = await saveCoreTlsSettings({ expected: tlsSettings, settings: { enabled: tlsDraft.enabled, cert, key } });
      setTlsSettings(result); setTlsDraft({ enabled: result.enabled, cert: result.cert, key: result.key });
      if (!selectedRemoteEndpoint() && coreStatus?.running) {
        publishStatus(await restartCoreProcess()); tlsFeedback.showNotice({ key: 'config.tls.notice.savedAndRestarted' }, 'success');
      } else tlsFeedback.showNotice({ key: 'config.tls.notice.saved' }, 'success');
      setTlsSavedStatusVisible(true);
      return true;
    } catch (error) { setTlsError(String(error)); void refreshStatus(); void loadTlsSettings('preserve'); return false; }
    finally { setBusyAction(null); }
  };

  const selectTlsFile = async (target: 'cert' | 'key') => {
    if (selectedRemoteEndpoint() || tlsSettings === null || busyAction !== null || tlsFileSelecting !== null) return;
    setTlsFileSelecting(target); setTlsError('');
    try {
      const selected = await pickPemFile(t(target === 'cert' ? 'config.tls.selectCertTitle' : 'config.tls.selectKeyTitle'), t(target === 'cert' ? 'config.tls.certFile' : 'config.tls.keyFile'), target);
      if (typeof selected !== 'string') return;
      setTlsSavedStatusVisible(false); setTlsDraft((prev) => ({ ...prev, [target]: selected }));
    } catch (error) { setTlsError(t('config.tls.error.selectFileFailed', { error: String(error) })); }
    finally { setTlsFileSelecting(null); }
  };

  const saveNetworkEndpointSettings = async (): Promise<boolean> => {
    networkFeedback.clearNotice();
    if (!settings || busyAction !== null) return false;
    const [host, port] = [netDraft.host.trim(), Number(netDraft.port)];
    setNetErrors((prev) => ({ ...prev, host: '', port: '' }));
    if (!host) { setNetErrors((prev) => ({ ...prev, host: t('config.error.hostRequired') })); networkFeedback.showNotice({ key: 'config.error.hostRequired' }, 'error'); return false; }
    if (!isValidPort(port)) { setNetErrors((prev) => ({ ...prev, port: t('config.error.portRange') })); networkFeedback.showNotice({ key: 'config.error.portRange' }, 'error'); return false; }
    const changed = port !== settings.port || host !== settings.host;
    setBusyAction('network');
    try {
      const result = await saveNetworkEndpointSettingsCommand({ expected: settings, settings: { host, port } });
      netDirtyRef.current.host = false; netDirtyRef.current.port = false;
      applySettings(result, 'preserve'); setLoadError('');
      if (changed && !selectedRemoteEndpoint() && coreStatus?.running) {
        try { publishStatus(await restartCoreProcess()); networkFeedback.showNotice({ key: 'config.notice.networkRestarted' }, 'success'); }
        catch (err) { await refreshStatus(); networkFeedback.showNotice({ key: 'config.error.networkRestartFailed', variables: { error: String(err) } }, 'error'); }
      } else networkFeedback.showNotice({ key: changed ? 'config.notice.networkNextStart' : 'config.notice.networkUpdated' }, 'success');
      return true;
    } catch (err) { networkFeedback.showNotice({ key: 'config.error.saveFailed', variables: { error: String(err) } }, 'error'); void loadSettings('preserve'); return false; }
    finally { setBusyAction(null); }
  };

  const normalizedWebUiHostDraft = webUiDraft.host.trim().replace(/^\[|\]$/g, '');
  const webUiNetworkDirty = Boolean(webUiNetwork && (normalizedWebUiHostDraft !== webUiNetwork.savedHost || webUiDraft.port.trim() !== String(webUiNetwork.savedPort)));
  const webUiNetworkOverridden = Boolean(webUiNetwork && (['cli', 'env'].includes(webUiNetwork.hostSource) || ['cli', 'env'].includes(webUiNetwork.portSource)));

  const discardWebUiNetworkDraft = () => {
    if (!webUiNetwork) return;
    setWebUiDraft({ host: webUiNetwork.savedHost, port: String(webUiNetwork.savedPort), hostErr: '', portErr: '' });
    webUiNetworkFeedback.clearNotice();
  };

  const saveWebUiNetworkSettings = async (): Promise<boolean> => {
    webUiNetworkFeedback.clearNotice();
    if (!webUiNetwork || busyAction !== null) return false;
    const [host, port] = [normalizedWebUiHostDraft, Number(webUiDraft.port)];
    setWebUiDraft((p) => ({ ...p, hostErr: '', portErr: '' }));
    if (!host) { setWebUiDraft((p) => ({ ...p, hostErr: st('webUiNetworkHostInvalid') })); webUiNetworkFeedback.showNotice(st('webUiNetworkHostInvalid'), 'error'); return false; }
    if (!isValidPort(port)) { setWebUiDraft((p) => ({ ...p, portErr: t('config.error.portRange') })); webUiNetworkFeedback.showNotice({ key: 'config.error.portRange' }, 'error'); return false; }
    setBusyAction('webui-network');
    try {
      const saved = await webServer.saveNetworkSettings(host, port);
      if (!mountedRef.current) return true;
      setWebUiNetwork(saved); setWebUiDraft({ host: saved.savedHost, port: String(saved.savedPort), hostErr: '', portErr: '' });
      webUiNetworkFeedback.showNotice(st(saved.restartRequired ? 'webUiNetworkSaved' : 'webUiNetworkSavedActive'), 'success');
      return true;
    } catch (err) { webUiNetworkFeedback.showNotice(err instanceof Error ? err.message : String(err), 'error'); return false; }
    finally { if (mountedRef.current) setBusyAction(null); }
  };

  const runNetSave = async (
    action: 'retry' | 'routing', dirtyKeys: readonly NetworkDraftField[],
    task: () => Promise<CoreConfigSettings>, noticeKey: 'config.notice.retryUpdated' | 'config.notice.sessionRoutingUpdated',
    feedback: ReturnType<typeof useAppNotice>,
  ): Promise<boolean> => {
    setBusyAction(action);
    try {
      const result = await task();
      dirtyKeys.forEach((k) => { netDirtyRef.current[k] = false; });
      applySettings(result, 'preserve'); setLoadError('');
      feedback.showNotice({ key: noticeKey }, 'success');
      return true;
    } catch (err) {
      feedback.showNotice({ key: 'config.error.saveFailed', variables: { error: String(err) } }, 'error');
      void loadSettings('preserve');
      return false;
    } finally { setBusyAction(null); }
  };

  const saveRetrySettings = async (): Promise<boolean> => {
    retryFeedback.clearNotice();
    if (!settings || busyAction !== null) return false;
    const raw = [netDraft.requestRetry, netDraft.maxRetryCredentials, netDraft.maxRetryInterval, netDraft.streamingBootstrapRetries];
    const nums = raw.map(Number);
    if (raw.some((v) => !v.length) || nums.some((v, i) => !Number.isInteger(v) || v < (i === 2 ? -2147483648 : 0) || v > (i === 2 ? 2147483647 : 4294967295))) {
      const msg = templateText(templateMessages.retryRange, locale);
      setNetErrors((p) => ({ ...p, retry: msg })); retryFeedback.showNotice(msg, 'error'); return false;
    }
    setNetErrors((p) => ({ ...p, retry: '' }));
    const [requestRetry, maxRetryCredentials, maxRetryInterval, streamingBootstrapRetries] = nums;
    return runNetSave('retry', RETRY_NET_FIELDS, () => saveRetrySettingsCommand({ expected: settings, settings: { disableCooling: netDraft.disableCooling, requestRetry, maxRetryCredentials, maxRetryInterval, streamingBootstrapRetries } }), 'config.notice.retryUpdated', retryFeedback);
  };

  const saveSessionRoutingSettings = async (): Promise<boolean> => {
    routingFeedback.clearNotice();
    if (!settings || busyAction !== null) return false;
    const routingSessionAffinityTtl = netDraft.sessionTtl.trim();
    if (routingSessionAffinityTtl && !SESSION_TTL_PATTERN.test(routingSessionAffinityTtl)) {
      setNetErrors((p) => ({ ...p, sessionTtl: t('config.error.sessionTtlFormat') })); routingFeedback.showNotice({ key: 'config.error.sessionTtlFormat' }, 'error'); return false;
    }
    setNetErrors((p) => ({ ...p, sessionTtl: '' }));
    return runNetSave('routing', ['sessionAffinity', 'sessionTtl'], () => saveSessionRoutingSettingsCommand({ expected: settings, settings: { routingSessionAffinity: netDraft.sessionAffinity, routingSessionAffinityTtl } }), 'config.notice.sessionRoutingUpdated', routingFeedback);
  };

  // ---------- Discard & Dirty tracking ----------

  const resetNetFields = (keys: readonly NetworkDraftField[], errClear: Partial<typeof netErrors>) => {
    if (!settings) return;
    const fresh = netDraftFromSettings(settings);
    keys.forEach((k) => { netDirtyRef.current[k] = false; });
    setNetDraft((p) => ({ ...p, ...Object.fromEntries(keys.map((k) => [k, fresh[k]])) }));
    setNetErrors((p) => ({ ...p, ...errClear }));
  };
  const discardNetworkEndpointDraft = () => resetNetFields(['port', 'host'], { host: '', port: '' });
  const discardSessionRoutingDraft = () => resetNetFields(['sessionAffinity', 'sessionTtl'], { sessionTtl: '' });
  const discardRetryDraft = () => resetNetFields(RETRY_NET_FIELDS, { retry: '' });
  const discardTlsDraft = () => { if (tlsSettings) { setTlsDraft({ enabled: tlsSettings.enabled, cert: tlsSettings.cert, key: tlsSettings.key }); setTlsError(''); } };
  const discardProxyDraft = () => { const restored = proxyState?.config ?? DEFAULT_REVERSE_PROXY_DRAFT; setProxyDraft(restored); syncProxyPortInputs(restored); setProxyDirty(false); setProxyFieldErrors({}); };
  const discardLoggingDraft = () => { if (settings) { setLogDraft(logDraftFromSettings(settings)); logDirtyRef.current = false; setLoggingError(''); } };

  const coreUnavailable = loading || settings === null;
  const nativeSectionsPending = loading || loadError !== '';
  const networkSettingsDirty = Boolean(settings) && (netDraft.host.trim() !== settings?.host || netDraft.port !== String(settings?.port));
  const sessionRoutingDirty = Boolean(settings) && (netDraft.sessionAffinity !== settings?.routingSessionAffinity || netDraft.sessionTtl.trim() !== settings?.routingSessionAffinityTtl);
  const retrySettingsDirty = Boolean(settings) && (netDraft.disableCooling !== settings?.disableCooling || netDraft.requestRetry !== String(settings?.requestRetry) || netDraft.maxRetryCredentials !== String(settings?.maxRetryCredentials) || netDraft.maxRetryInterval !== String(settings?.maxRetryInterval) || netDraft.streamingBootstrapRetries !== String(settings?.streamingBootstrapRetries));
  const loggingSettingsDirty = Boolean(settings) && (logDraft.debug !== settings?.debug || logDraft.commercialMode !== settings?.commercialMode || logDraft.loggingToFile !== settings?.loggingToFile || logDraft.logsMaxTotalSize !== String(settings?.logsMaxTotalSizeMb) || logDraft.errorLogsMaxFiles !== String(settings?.errorLogsMaxFiles) || logDraft.usageStatistics !== settings?.usageStatisticsEnabled || logDraft.redisUsageRetention !== String(settings?.redisUsageQueueRetentionSeconds));
  const tlsSettingsDirty = tlsSettings !== null && (tlsDraft.enabled !== tlsSettings.enabled || tlsDraft.cert.trim() !== tlsSettings.cert || tlsDraft.key.trim() !== tlsSettings.key);
  tlsDirtyRef.current = tlsSettingsDirty;

  const tlsStatusLabel = tlsSettingsLoading ? t('common.loading') : tlsSettings === null ? t('common.unavailable') : tlsSettingsDirty ? t('config.network.unsaved') : tlsSavedStatusVisible ? t('config.network.saved') : '';
  const tlsStatusIsSaved = !tlsSettingsLoading && tlsSettings !== null && !tlsSettingsDirty && tlsSavedStatusVisible;
  const networkControlsDisabled = coreUnavailable || busyAction === 'network';
  const routingControlsDisabled = coreUnavailable || busyAction === 'routing';
  const retryControlsDisabled = coreUnavailable || busyAction === 'retry';
  const diagnosticsControlsDisabled = coreUnavailable || busyAction === 'logging' || busyAction === 'open-logs';
  const tlsControlsDisabled = tlsSettingsLoading || tlsSettings === null || busyAction === 'tls';

  const templateGroups = settingsTemplateGroups[activeSubpage];
  const softwareTabTitle = templateText(settingsCategories.find((item) => item.id === 'software')!.title, locale);

  // Lazy search index: only built and filtered when user actually types a search query.
  const searchEntries = useMemo<SettingSearchEntry[]>(() => {
    if (!searching) return [];
    const nativeEntries: SettingSearchEntry[] = [
      { category: 'general', target: 'config-native-keys', title: t('config.keys.title'), context: '', keywords: 'API key token 鉴权密钥 api-keys access' },
      { category: 'general', target: 'config-native-network', title: st('nativeNetwork'), context: '', keywords: `${t('config.network.port')} ${t('config.network.listenHost')} ${t('kernel.control.allowLan')} server host port LAN 8317 127.0.0.1 0.0.0.0 允许局域网 局域网 监听地址与端口 内核服务监听 监听 地址` },
      { category: 'general', target: 'config-native-management', title: t('config.webuiKey.title'), context: 'management.secret-key', keywords: `${t('config.webuiKey.title')} ${st('coreManagementKeySubtitle')} management secret-key remote-management 内核管理密钥 管理密钥 后台密钥 密钥` },
      ...(webUiNetworkSupported ? [{ category: 'general' as const, target: 'config-webui-network', title: st('webUiNetworkTitle'), context: 'config.toml [webui]', keywords: `${t('config.network.port')} ${t('config.network.listenHost')} ${t('kernel.control.allowLan')} webui ecpa-web config.toml host port LAN 9317 127.0.0.1 0.0.0.0 允许局域网 监听 地址 端口` }] : []),
      ...(webUiPasswordSupported ? [{ category: 'general' as const, target: 'config-webui-password', title: st('webUiPasswordTitle'), context: 'config.toml [webui]', keywords: 'webui ecpa-web password login secret 登录密码 登录密钥 访问密码 密码 密钥 config.toml' }] : []),
      ...(!external ? [{ category: 'general' as const, target: 'config-system-proxy', title: st('outboundProxyTitle'), context: t('config.network.systemProxy'), keywords: 'IP proxy HTTP SOCKS 代理 URL 系统代理' }] : []),
      { category: 'general', target: 'config-github-token', field: 'config-input-github-token', title: st('githubTokenTitle'), context: 'server.github-token', keywords: 'GitHub token GITHUB_TOKEN ghp 令牌 限流 插件 面板 更新 版本' },
      { category: 'general', target: 'config-native-tls', title: t('config.tls.enable'), context: '', keywords: `${t('config.tls.cert')} ${t('config.tls.key')} TLS HTTPS cert key certificate 证书 私钥 加密` },
      { category: 'proxy', target: 'config-native-reverse-proxy', title: st('reverseProxyTitle'), context: '', keywords: `${st('reverseProxyListenHost')} ${st('reverseProxyListenPort')} ${st('reverseProxyTargetPort')} ${st('reverseProxyCertPath')} ${st('reverseProxyKeyPath')} reverse proxy 反向代理 HTTPS 转发 监听 端口` },
      { category: 'routing', target: 'config-native-routing', title: st('nativeRouting'), context: '', keywords: `${t('config.network.sessionAffinity')} ${t('config.network.sessionTtl')} ${t('config.routing.title')} session affinity ttl routing strategy round-robin 会话 粘性 加权 轮询` },
      { category: 'routing', target: 'config-native-retry', title: st('nativeRetry'), context: '', keywords: `${t('config.network.enableCooling')} ${t('config.network.disableCooling')} ${t('config.network.requestRetry')} ${t('config.network.maxRetryCredentials')} ${t('config.network.maxRetryInterval')} ${t('config.network.streamingBootstrapRetries')} retry retries cooldown 重试 冷却 流式 失败 fallback` },
      { category: 'diagnostics', target: 'config-native-logging', title: t('config.diagnostics.title'), context: '', keywords: `${t('config.diagnostics.debug.title')} ${t('config.diagnostics.commercial.title')} ${t('config.diagnostics.fileLogging.title')} ${t('config.diagnostics.usage.title')} ${t('config.diagnostics.maxSize.title')} ${t('config.diagnostics.errorFiles.title')} ${t('config.diagnostics.redisRetention.title')} debug commercial-mode logging logs usage statistics redis retention 日志 调试 商业模式 用量 统计 留存 文件 容量` },
      { category: 'software', target: 'config-native-software', title: t('config.software.title'), context: '', keywords: `${t('config.software.autostart')} ${t('config.software.startCoreOnLaunch')} ${t('config.software.silentStart')} ${t('config.software.signInNotifications')} ${t('config.software.closeBehavior')} ${t('config.software.defaultTerminal')} startup autostart silent tray close terminal notification sign-in 软件 自启动 启动 静默 托盘 关闭 终端 通知 登录` },
      { category: 'aliases', target: 'config-native-aliases', title: t('app.nav.thinkingAliases'), context: '', keywords: 'thinking reasoning speed aliases effort 思考 推理 速度 别名 模型' },
      { category: 'sensitiveWords', target: 'config-native-sensitive-words', title: t('config.sensitiveWords.title'), context: t('config.sensitiveWords.replacements'), keywords: 'sensitive words replacements filters antigravity devin regex RE2 sensitive-patterns-replace 敏感词 内容 过滤 替换 正则表达式' },
    ];
    return [
      ...nativeEntries,
      ...settingsCategories.flatMap((cat) => settingsTemplateGroups[cat.id].flatMap((group) => group.fields.map((field, index) => ({
        category: cat.id, target: `config-group-${group.id}`, field: `template-field-${group.id}-${index}`,
        title: templateText(field.label, locale), context: templateText(group.title, locale),
        keywords: `${templateText(field.label, locale)} ${templateText(group.description, locale)} ${field.path.join('.')}`,
      })))),
    ];
  }, [searching, locale, t, webUiNetworkSupported, webUiPasswordSupported, external]);

  const categoryTitleMap = useMemo(() => new Map(settingsCategories.map((c) => [c.id, templateText(c.title, locale)])), [locale]);
  const searchResults = useMemo(() => {
    if (!searching) return [];
    const terms = settingsSearch.trim().toLocaleLowerCase().split(/\s+/);
    return searchEntries.filter((entry) => {
      const hay = `${entry.title} ${entry.context} ${entry.keywords} ${categoryTitleMap.get(entry.category) ?? ''}`.toLocaleLowerCase();
      return terms.every((term) => hay.includes(term));
    });
  }, [searching, settingsSearch, searchEntries, categoryTitleMap]);

  const dirtyNativeSections = [
    { key: 'network', dirty: networkSettingsDirty, category: 'general' as const, target: 'config-native-network', label: st('nativeNetwork'), save: saveNetworkEndpointSettings, discard: discardNetworkEndpointDraft },
    { key: 'webui-network', dirty: webUiNetworkDirty, category: 'general' as const, target: 'config-webui-network', label: st('webUiNetworkTitle'), save: saveWebUiNetworkSettings, discard: discardWebUiNetworkDraft },
    { key: 'outbound-proxy', dirty: !external && outboundProxyDirty, category: 'general' as const, target: 'config-system-proxy', label: st('outboundProxyTitle'), save: performSaveOutboundProxy, discard: () => updateOutboundProxy(null) },
    { key: 'github-token', dirty: githubTokenDirty, category: 'general' as const, target: 'config-github-token', label: st('githubTokenTitle'), save: saveGithubToken, discard: discardGithubTokenDraft },
    { key: 'tls', dirty: tlsSettingsDirty, category: 'general' as const, target: 'config-native-tls', label: t('config.tls.enable'), save: saveTlsSettings, discard: discardTlsDraft },
    { key: 'proxy', dirty: proxyDirty, category: 'proxy' as const, target: 'config-native-reverse-proxy', label: st('reverseProxyTitle'), save: handleProxySave, discard: discardProxyDraft },
    { key: 'routing', dirty: sessionRoutingDirty, category: 'routing' as const, target: 'config-native-routing', label: st('nativeRouting'), save: saveSessionRoutingSettings, discard: discardSessionRoutingDraft },
    { key: 'retry', dirty: retrySettingsDirty, category: 'routing' as const, target: 'config-native-retry', label: st('nativeRetry'), save: saveRetrySettings, discard: discardRetryDraft },
    { key: 'logging', dirty: loggingSettingsDirty, category: 'diagnostics' as const, target: 'config-native-logging', label: t('config.diagnostics.title'), save: saveCoreLoggingSettings, discard: discardLoggingDraft },
  ].filter((s) => s.dirty);

  const dirtyDescriptors: Array<{ key: string; category: ConfigSubpage; target: string; label: string }> = [
    ...dirtyNativeSections.map(({ key, category, target, label }) => ({ key, category, target, label })),
    ...(sensitiveWordsDirty ? [{ key: 'sensitiveWords', category: 'sensitiveWords' as const, target: 'config-native-sensitive-words', label: t('config.sensitiveWords.title') }] : []),
    ...dirtyTemplateGroups.flatMap((groupId) => {
      const cat = settingsCategories.find((item) => settingsTemplateGroups[item.id].some((g) => g.id === groupId));
      const group = allSettingsTemplateGroups.find((item) => item.id === groupId);
      return cat && group ? [{ key: `template-${groupId}`, category: cat.id, target: `config-group-${groupId}`, label: templateText(group.title, locale) }] : [];
    }),
  ];
  const anySaveBusy = savingAll || busyAction !== null || proxyAction !== null;

  const discardAllDirty = () => {
    if (anySaveBusy) return;
    dirtyNativeSections.forEach((s) => s.discard());
    if (dirtyTemplateGroups.length > 0) templateSectionRef.current?.discardAllDirtyGroups();
    if (sensitiveWordsDirty) void sensitiveWordsRef.current?.discardImmediate();
  };

  const saveAllDirty = async () => {
    if (anySaveBusy || dirtyDescriptors.length === 0) return;
    setSavingAll(true);
    try {
      const steps: Array<{ category: ConfigSubpage; target: string; run: () => Promise<boolean> }> = dirtyNativeSections.map((s) => ({ category: s.category, target: s.target, run: s.save }));
      if (dirtyTemplateGroups.length > 0) {
        const firstId = dirtyTemplateGroups[0];
        const firstCat = settingsCategories.find((item) => settingsTemplateGroups[item.id].some((g) => g.id === firstId))?.id ?? activeSubpage;
        steps.push({ category: firstCat, target: `config-group-${firstId}`, run: async () => (await templateSectionRef.current?.saveAllDirtyGroups()) ?? true });
      }
      if (sensitiveWordsDirty) steps.push({ category: 'sensitiveWords', target: 'config-native-sensitive-words', run: async () => (await sensitiveWordsRef.current?.save()) ?? true });
      for (const step of steps) { if (!(await step.run())) { navigateToSetting({ category: step.category, target: step.target }); break; } }
    } finally { setSavingAll(false); }
  };

  const handlersRef = useRef({ discardAllDirty, saveAllDirty, hasDirty: false });
  handlersRef.current = { discardAllDirty, saveAllDirty, hasDirty: dirtyDescriptors.length > 0 };
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => { if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 's' && handlersRef.current.hasDirty) { e.preventDefault(); void handlersRef.current.saveAllDirty(); } };
    const onNav = (e: Event) => {
      if (!handlersRef.current.hasDirty) return;
      const navEvent = e as AppNavigationRequest;
      navEvent.preventDefault();
      void askConfirmation({ title: t('ui.ux.unsavedLeaveTitle'), message: t('ui.ux.unsavedLeaveDesc'), confirmText: t('ui.ux.discardAndLeave'), cancelText: t('ui.ux.stayOnPage'), variant: 'danger' })
        .then((confirmed) => { if (confirmed) { handlersRef.current.discardAllDirty(); navEvent.detail(); } });
    };
    const onBeforeUnload = (e: BeforeUnloadEvent) => { if (handlersRef.current.hasDirty) { e.preventDefault(); e.returnValue = ''; } };
    window.addEventListener('keydown', onKeyDown); window.addEventListener(APP_NAVIGATION_REQUEST_EVENT, onNav); window.addEventListener('beforeunload', onBeforeUnload);
    return () => { window.removeEventListener('keydown', onKeyDown); window.removeEventListener(APP_NAVIGATION_REQUEST_EVENT, onNav); window.removeEventListener('beforeunload', onBeforeUnload); };
  }, [askConfirmation, t]);

  const stickyMulti = STICKY_MULTI_LABELS[locale] ?? STICKY_MULTI_LABELS.default;
  const dirtyLabels = { discardLabel: t('agents.catalog.discard'), saveLabel: t('common.save'), savingLabel: t('common.saving') };
  const retryInputs: Array<{ id: string; key: 'requestRetry' | 'maxRetryCredentials' | 'maxRetryInterval' | 'streamingBootstrapRetries'; label: string; hint: string; signed?: boolean }> = [
    { id: 'config-input-config-network-requestRetry', key: 'requestRetry', label: t('config.network.requestRetry'), hint: templateText(templateMessages.retryHint, locale) },
    { id: 'config-input-config-network-maxRetryCredentials', key: 'maxRetryCredentials', label: t('config.network.maxRetryCredentials'), hint: templateText(templateMessages.credentialsHint, locale) },
    { id: 'config-input-config-network-maxRetryInterval', key: 'maxRetryInterval', label: t('config.network.maxRetryInterval'), hint: templateText(templateMessages.waitHint, locale), signed: true },
    { id: 'config-input-config-network-streamingBootstrapRetries', key: 'streamingBootstrapRetries', label: t('config.network.streamingBootstrapRetries'), hint: t('config.network.streamingBootstrapRetriesHint') },
  ];

  return (
    <section className="page config-page" aria-label={st('title')}>
      {confirmationDialog}
      <div className="config-settings-layout">
        <PageHeader className="config-settings-topnav" title={st('title')}
          tabs={<Tabs ref={categoryNavRef} className="config-subpage-tabs secondary-page-tabs" aria-label={t('config.tabs.label')} value={activeSubpage} onChange={activateConfigSubpage}
            items={settingsCategories.map((item) => ({ value: item.id, id: `config-subpage-tab-${item.id}`, panelId: 'config-subpage-panel', label: templateText(item.title, locale) }))} />}
          actions={<SearchInput ref={searchRef} containerClassName="config-settings-search" aria-label={st('search')} placeholder={st('searchHint')} clearLabel={st('clearSearch')} value={settingsSearch} onChange={setSettingsSearch}
            trailing={!searching ? <kbd className="config-settings-search-key" aria-hidden="true">/</kbd> : null} />}
        />

        <div className="config-settings-content" id="config-subpage-panel" role="tabpanel" aria-labelledby={`config-subpage-tab-${activeSubpage}`}>
          {searching ? (
            <section className="config-search-results" aria-label={st('results')}>
              <div className="config-search-heading"><h2>{st('results')}</h2><span role="status">{searchResults.length}</span></div>
              {searchResults.length ? (
                <div className="surface-card config-search-result-list">
                  {searchResults.map((entry) => (
                    <button type="button" key={`${entry.target}-${entry.field ?? ''}`} onClick={() => navigateToSetting(entry)}>
                      <span className="config-search-result-copy">
                        <strong>{entry.title}</strong>
                        <small>{categoryTitleMap.get(entry.category)}{entry.context ? ` / ${entry.context}` : ''}</small>
                      </span>
                      <ChevronRight size={17} aria-hidden="true" />
                    </button>
                  ))}
                </div>
              ) : <EmptyState variant="box" className="config-search-empty">{st('noResults')}</EmptyState>}
            </section>
          ) : null}

          {loadError ? (
            <EmptyState variant="box" className="config-load-error" tone="error" role="alert" icon={<AlertCircle size={24} />} title={t('config.unavailable')}
              action={<button type="button" className="secondary-button compact-button" onClick={() => void loadSettings()}><RefreshCw size={16} aria-hidden="true" />{t('common.retry')}</button>}>
              <span title={loadError}>{loadError}</span>
            </EmptyState>
          ) : null}

          <div className="config-settings-cards">
            {!searching && activeSubpage === 'general' ? (
              <>
                <ApiKeySection settings={settings} pending={nativeSectionsPending} busy={busyAction !== null} visible onMutate={runMutation} />
                <GeneralServiceCards
                  settings={settings} tlsSettings={tlsSettings} external={external} pending={nativeSectionsPending} coreUnavailable={coreUnavailable} busyAction={busyAction}
                  hostDraft={netDraft.host} portDraft={netDraft.port} hostError={netErrors.host} portError={netErrors.port}
                  networkDirty={networkSettingsDirty} networkDisabled={networkControlsDisabled} networkFeedback={networkFeedback}
                  onHostChange={(host) => patchNet({ host }, { host: '' })} onPortChange={(port) => patchNet({ port }, { port: '' })}
                  onNetworkDiscard={discardNetworkEndpointDraft} onNetworkSave={() => void saveNetworkEndpointSettings()} onSaveManagementSecret={saveManagementSecret} onOpenWebUi={() => void openWebUi()}
                  webUiNetworkSupported={webUiNetworkSupported} webUiPasswordSupported={webUiPasswordSupported} webUiNetwork={webUiNetwork} webUiNetworkLoading={webUiNetworkLoading}
                  webUiHostDraft={webUiDraft.host} webUiPortDraft={webUiDraft.port} webUiHostError={webUiDraft.hostErr} webUiPortError={webUiDraft.portErr}
                  webUiNetworkDirty={webUiNetworkDirty} webUiNetworkOverridden={webUiNetworkOverridden} webUiNetworkFeedback={webUiNetworkFeedback}
                  onWebUiHostChange={(host) => setWebUiDraft((p) => ({ ...p, host, hostErr: '' }))} onWebUiPortChange={(port) => setWebUiDraft((p) => ({ ...p, port, portErr: '' }))}
                  onWebUiDiscard={discardWebUiNetworkDraft} onWebUiSave={() => void saveWebUiNetworkSettings()} onSetWebUiPasswordBusy={(busy) => setBusyAction(busy ? 'webui-password' : null)}
                  outboundProxy={outboundProxy} detectedProxyUrl={detectedProxyUrl} outboundProxyDirty={outboundProxyDirty} outboundProxyDisabled={outboundProxyDisabled}
                  outboundProxyError={outboundProxyError} outboundProxyFeedback={outboundProxyFeedback} onOutboundProxyChange={updateOutboundProxy}
                  onOutboundProxySave={(e: FormEvent) => { e.preventDefault(); void performSaveOutboundProxy(); }}
                  githubTokenDraft={githubTokenDraft} githubTokenDirty={githubTokenDirty} githubTokenDisabled={githubTokenDisabled}
                  githubTokenLoading={githubTokenLoading} githubTokenError={githubTokenError} githubTokenFeedback={githubTokenFeedback}
                  onGithubTokenChange={(value) => { setGithubTokenDraft(value); setGithubTokenError(''); githubTokenFeedback.clearNotice(); }}
                  onGithubTokenDiscard={discardGithubTokenDraft}
                  onGithubTokenSave={(e: FormEvent) => { e.preventDefault(); void saveGithubToken(); }}
                />
                <section id="config-native-tls" tabIndex={-1} className="surface-card config-network-section" aria-labelledby="config-tls-section-title">
                  <div className="config-network-section-heading config-tls-section-heading">
                    <div className="config-tls-section-title">
                      <LockKeyhole size={18} aria-hidden="true" />
                      <h3 id="config-tls-section-title">{t('config.tls.enable')}</h3>
                      <SettingsHelp label={t('config.tls.enable')}>{t('config.tls.enableDescription')} {t('config.tls.restartHint')}</SettingsHelp>
                    </div>
                    <div className="config-heading-actions">
                      {tlsSettingsDirty ? <DirtyActions {...dirtyLabels} disabled={tlsControlsDisabled || tlsFileSelecting !== null} saving={busyAction === 'tls'} onDiscard={discardTlsDraft} onSave={() => void saveTlsSettings()} />
                        : busyAction === 'tls' ? <span className="state-pill">{t('common.saving')}</span>
                        : tlsStatusLabel ? <span className={`state-pill ${tlsStatusIsSaved ? 'success' : ''}`}>{tlsStatusLabel}</span> : null}
                      <Switch title={t('config.tls.enable')} aria-label={t('config.tls.enable')} checked={tlsDraft.enabled} disabled={tlsControlsDisabled} onChange={(e) => { const enabled = e.currentTarget.checked; setTlsSavedStatusVisible(false); setTlsError(''); setTlsDraft((p) => ({ ...p, enabled })); }} />
                    </div>
                  </div>
                  {nativeSectionsPending ? <NativeSkeleton /> : (
                    <>
                      {tlsDraft.enabled || tlsError ? (
                        <div className="config-tls-content">
                          {tlsDraft.enabled ? (
                            <div className="config-tls-fields">
                              {(['cert', 'key'] as const).map((kind) => (
                                <div key={kind} className="config-network-field">
                                  <span className="config-field-label">
                                    <span>{t(`config.tls.${kind}`)}</span>
                                    <SettingsHelp label={t(`config.tls.${kind}`)}>{t(`config.tls.${kind}Hint`)}</SettingsHelp>
                                  </span>
                                  <div className="config-tls-path-control">
                                    <input className={`config-network-input ${tlsError && !tlsDraft[kind].trim() ? 'error' : ''}`} type="text" value={tlsDraft[kind]} aria-label={t(`config.tls.${kind}`)}
                                      disabled={tlsControlsDisabled || tlsFileSelecting !== null} placeholder={t(`config.tls.${kind}Placeholder`)}
                                      onChange={(e) => { const value = e.currentTarget.value; setTlsSavedStatusVisible(false); setTlsError(''); setTlsDraft((p) => ({ ...p, [kind]: value })); }} />
                                    <button type="button" className="secondary-button compact-button config-tls-browse-button" disabled={Boolean(selectedRemoteEndpoint()) || tlsControlsDisabled || tlsFileSelecting !== null}
                                      title={t(selectedRemoteEndpoint() ? 'remote.serverFilePath' : (kind === 'cert' ? 'config.tls.selectCertTitle' : 'config.tls.selectKeyTitle'))} onClick={() => void selectTlsFile(kind)}>
                                      <FolderOpen size={16} aria-hidden="true" />{tlsFileSelecting === kind ? t('common.processing') : t('config.tls.browse')}
                                    </button>
                                  </div>
                                </div>
                              ))}
                            </div>
                          ) : null}
                          <MessageNotice message={tlsError} onDismiss={() => setTlsError('')} />
                        </div>
                      ) : null}
                      {renderFeedback(tlsFeedback)}
                      {tlsSettingsDirty ? <Notice tone="warn" icon={<AlertCircle size={16} />}>{st(external ? 'externalRestart' : 'restart')}</Notice> : null}
                    </>
                  )}
                </section>
              </>
            ) : null}

            {searching || activeSubpage !== 'proxy' ? null : (
              <section id="config-native-reverse-proxy" tabIndex={-1} className="surface-card config-network-section" aria-labelledby="config-reverse-proxy-section-title">
                <div className="config-network-section-heading config-tls-section-heading">
                  <div className="config-tls-section-title">
                    <Network size={18} aria-hidden="true" />
                    <h3 id="config-reverse-proxy-section-title">{st('reverseProxyTitle')}</h3>
                    <SettingsHelp label={st('reverseProxyTitle')}>{st('reverseProxyIntro')} {st('reverseProxyEnableHint')} {st('reverseProxySaveApplyHint')}</SettingsHelp>
                  </div>
                  <div className="config-heading-actions">
                    {proxyAction !== null ? <span className="state-pill">{t('common.saving')}</span> : proxyState ? <span className={`state-pill ${proxyState.running ? 'success' : ''}`}>{proxyState.running ? st('reverseProxyRunning') : st('reverseProxyStopped')}</span> : null}
                    {!external && proxyDirty ? <DirtyActions {...dirtyLabels} disabled={proxyControlsDisabled || proxyInitialLoading} saving={proxyAction === 'save'} onDiscard={discardProxyDraft} onSave={() => void handleProxySave()} /> : null}
                    {!external ? <Switch title={st('reverseProxyEnable')} aria-label={st('reverseProxyEnable')} aria-checked={proxyDraft.enabled} checked={proxyDraft.enabled} disabled={proxyControlsDisabled} onChange={(e) => { void handleProxyToggle(e.currentTarget.checked); }} /> : null}
                  </div>
                </div>

                {external ? <Notice tone="info">{st('externalUnsupported')}</Notice> : proxyInitialLoading ? (
                  <div className="config-tls-content" aria-busy="true">
                    {Array.from({ length: 3 }, (_, i) => <div className="config-key-row skeleton" key={i} aria-hidden="true"><span /><span /></div>)}
                  </div>
                ) : (
                  <div className="config-tls-content">
                    {backendNotReady ? <Notice tone="warn" className="config-reverse-proxy-backend-notice">{st('reverseProxyBackendNotReady')}</Notice> : null}
                    <div className={`surface-section surface-muted config-network-grid config-reverse-proxy-status-bar${proxyState?.running ? ' is-running' : ''}`} aria-label={st('reverseProxyStatus')}>
                      <div className="config-network-field">
                        <span className="config-field-label"><span>{st('reverseProxyStatusRunning')}</span></span>
                        <span className="config-rp-status-value"><span className={`config-rp-status-dot${proxyState?.running ? ' is-running' : ''}`} aria-hidden="true" /><span>{proxyState?.running ? st('reverseProxyRunning') : st('reverseProxyStopped')}</span></span>
                      </div>
                      <div className="config-network-field"><span className="config-field-label"><span>{st('reverseProxyStatusListening')}</span></span><span>{proxyState?.listening ?? '—'}</span></div>
                      <div className="config-network-field"><span className="config-field-label"><span>{st('reverseProxyStatusTarget')}</span></span><span>{proxyState?.target ?? '—'}</span></div>
                      <div className="config-network-field"><span className="config-field-label"><span>{st('reverseProxyStatusRequests')}</span></span><span>{String(proxyState?.requestsTotal ?? 0)}</span></div>
                    </div>

                    {proxyState?.running && proxyState.listening ? (() => {
                      const configuredHost = proxyState.config?.listenHost?.trim();
                      const isWildcard = !configuredHost || configuredHost === '0.0.0.0' || configuredHost === '::';
                      const clientHost = isWildcard ? (proxyLanIp ?? `<${st('reverseProxyRouteHostPlaceholder')}>`) : (configuredHost.includes(':') ? `[${configuredHost}]` : configuredHost);
                      return (
                        <div className="config-rp-route-bar is-live" aria-label={st('reverseProxyRouteTitle')}>
                          <span className="config-rp-route-item"><span className="config-rp-route-label">{st('reverseProxyRoutePublic')}</span><code>{`https://${clientHost}:${proxyState.listening.split(':').pop() ?? ''}`}</code></span>
                          <span className="config-rp-route-forward" aria-hidden="true"><span>{st('reverseProxyForwardTo')}</span><ArrowRight size={14} /></span>
                          <span className="config-rp-route-item"><span className="config-rp-route-label">{st('reverseProxyRouteLocal')}</span><code>{proxyState.target ?? '—'}</code></span>
                          <SettingsHelp label={st('reverseProxyRouteTitle')}>{st('reverseProxyRouteClientHint')}</SettingsHelp>
                        </div>
                      );
                    })() : null}

                    {proxyState?.hardening ? (
                      proxyState.hardening.loopbackBind && proxyState.hardening.trustedProxies && !proxyState.hardening.restartRequired ? <Notice tone="success">{st('reverseProxyHardeningOk')}</Notice>
                        : proxyState.running && proxyState.hardening.restartRequired ? <Notice tone="warn">{st('reverseProxyHardeningPending')}</Notice>
                        : proxyState.running && (!proxyState.hardening.loopbackBind || !proxyState.hardening.trustedProxies) ? <Notice tone="warn">{st('reverseProxyHardeningFailed')}</Notice> : null
                    ) : null}

                    {proxyState?.error ? <Notice tone="error" className="config-reverse-proxy-error">{proxyState.error}</Notice> : null}
                    <div aria-live="polite">{renderFeedback(proxyFeedback)}</div>

                    <div className="config-rp-topology">
                      <div className="surface-section surface-muted config-rp-node">
                        <div className="config-rp-node-header">
                          <span className="config-field-label">
                            <label htmlFor="config-input-reverse-proxy-listen-host">{st('reverseProxyListenEndpoint')}</label>
                            <SettingsHelp label={st('reverseProxyListenEndpoint')}>{st('reverseProxyListenHostHint')}（{st('reverseProxyBindHint')}） · {st('reverseProxyListenPortHint')} · {st('reverseProxyRoutePreview')}：{st('reverseProxyRouteClientHint')}</SettingsHelp>
                          </span>
                          <span className="config-rp-proto-badge is-https">HTTPS</span>
                        </div>
                        <div className="config-rp-split-inputs">
                          <input id="config-input-reverse-proxy-listen-host" className={`config-network-input config-rp-host-input ${proxyFieldErrors.listenHost ? 'error' : ''}`} type="text" autoComplete="off" spellCheck={false} value={proxyDraft.listenHost} disabled={proxyControlsDisabled} placeholder="0.0.0.0" aria-label={st('reverseProxyListenHost')} aria-invalid={Boolean(proxyFieldErrors.listenHost)} aria-describedby={proxyFieldErrors.listenHost ? 'config-reverse-proxy-listen-port-error' : undefined} onChange={(e) => { const nextHost = e.currentTarget.value; setProxyDraft((p) => ({ ...p, listenHost: nextHost })); setProxyDirty(true); clearProxyFieldError('listenHost'); }} />
                          <span className="config-rp-colon" aria-hidden="true">:</span>
                          <input id="config-input-reverse-proxy-listen-port" className={`config-network-input config-rp-port-input ${proxyFieldErrors.listenPort ? 'error' : ''}`} type="text" inputMode="numeric" pattern="[0-9]*" maxLength={5} autoComplete="off" spellCheck={false} value={listenPortInput} disabled={proxyControlsDisabled} placeholder="1 - 65535" aria-label={st('reverseProxyListenPort')} aria-invalid={Boolean(proxyFieldErrors.listenPort)} aria-describedby={proxyFieldErrors.listenPort ? 'config-reverse-proxy-listen-port-error' : undefined} onChange={(e) => updateProxyPortInput('listenPort', e.currentTarget.value, Boolean((e.nativeEvent as InputEvent).isComposing))} onCompositionEnd={(e) => updateProxyPortInput('listenPort', e.currentTarget.value, false)} />
                        </div>
                        <span id="config-reverse-proxy-listen-port-error" className="config-field-error" role="alert">{proxyFieldErrors.listenHost || proxyFieldErrors.listenPort}</span>
                      </div>

                      <div className="config-rp-connector" aria-hidden="true"><span className="config-rp-connector-label">{st('reverseProxyForwardTo')}</span><ArrowRight size={14} className="config-rp-connector-arrow" /></div>

                      <div className="surface-section surface-muted config-rp-node">
                        <div className="config-rp-node-header">
                          <span className="config-field-label">
                            <label htmlFor="config-input-reverse-proxy-target-port">{st('reverseProxyTargetEndpoint')}</label>
                            <SettingsHelp label={st('reverseProxyTargetEndpoint')}>{st('reverseProxyTargetPortHint')} {st('reverseProxyAdvancedHint')}</SettingsHelp>
                          </span>
                          <span className="config-rp-proto-badge">{st('reverseProxyRouteLocal')}</span>
                        </div>
                        <div className="config-rp-split-inputs">
                          <label htmlFor="config-input-reverse-proxy-target-port" className="config-rp-locked-host"><code>127.0.0.1</code></label>
                          <span className="config-rp-colon" aria-hidden="true">:</span>
                          <input id="config-input-reverse-proxy-target-port" className={`config-network-input config-rp-port-input ${proxyFieldErrors.targetPort ? 'error' : ''}`} type="text" inputMode="numeric" pattern="[0-9]*" maxLength={5} autoComplete="off" spellCheck={false} value={targetPortInput} disabled={proxyControlsDisabled} placeholder={String(settings?.port ?? 8317)} aria-label={st('reverseProxyTargetPort')} aria-invalid={Boolean(proxyFieldErrors.targetPort)} aria-describedby={proxyFieldErrors.targetPort ? 'config-reverse-proxy-target-port-error' : undefined} onChange={(e) => updateProxyPortInput('targetPort', e.currentTarget.value, Boolean((e.nativeEvent as InputEvent).isComposing))} onCompositionEnd={(e) => updateProxyPortInput('targetPort', e.currentTarget.value, false)} />
                        </div>
                        <span id="config-reverse-proxy-target-port-error" className="config-field-error" role="alert">{proxyFieldErrors.targetPort}</span>
                      </div>
                    </div>

                    <div className="config-network-grid">
                      <div className="config-network-field">
                        <span className="config-field-label"><label htmlFor="config-input-reverse-proxy-cert-path">{st('reverseProxyCertPath')}</label><SettingsHelp label={st('reverseProxyCertPath')}>{st('reverseProxyCertPathHint')} {st('reverseProxyCertIntro')}</SettingsHelp></span>
                        <div className="config-tls-path-control">
                          <input id="config-input-reverse-proxy-cert-path" name="rp-cert-path-nofill" autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false} className={`config-network-input ${proxyFieldErrors.certPath ? 'error' : ''}`} type="text" value={proxyDraft.certPath} disabled={proxyControlsDisabled || proxyFileSelecting !== null} placeholder={st('reverseProxyCertPlaceholder')} aria-invalid={Boolean(proxyFieldErrors.certPath)} aria-describedby={proxyFieldErrors.certPath ? 'config-reverse-proxy-cert-path-error' : undefined} onChange={(event) => updateProxyPath('certPath', event.currentTarget.value)} />
                          <button type="button" className="secondary-button compact-button config-tls-browse-button" disabled={proxyControlsDisabled || proxyFileSelecting !== null} title={st('reverseProxySelectCertTitle')} onClick={() => void selectProxyFile('cert')}><FolderOpen size={16} aria-hidden="true" />{proxyFileSelecting === 'cert' ? t('common.processing') : t('config.tls.browse')}</button>
                        </div>
                        <span id="config-reverse-proxy-cert-path-error" className="config-field-error" role="alert">{proxyFieldErrors.certPath}</span>
                      </div>

                      <div className="config-network-field">
                        <span className="config-field-label"><label htmlFor="config-input-reverse-proxy-key-path">{st('reverseProxyKeyPath')}</label><SettingsHelp label={st('reverseProxyKeyPath')}>{st('reverseProxyKeyPathHint')}</SettingsHelp></span>
                        <div className="config-tls-path-control">
                          <input id="config-input-reverse-proxy-key-path" name="rp-key-path-nofill" autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false} className={`config-network-input ${proxyFieldErrors.keyPath ? 'error' : ''}`} type="text" value={proxyDraft.keyPath} disabled={proxyControlsDisabled || proxyFileSelecting !== null} placeholder={st('reverseProxyKeyPlaceholder')} aria-invalid={Boolean(proxyFieldErrors.keyPath)} aria-describedby={proxyFieldErrors.keyPath ? 'config-reverse-proxy-key-path-error' : undefined} onChange={(event) => updateProxyPath('keyPath', event.currentTarget.value)} />
                          <button type="button" className="secondary-button compact-button config-tls-browse-button" disabled={proxyControlsDisabled || proxyFileSelecting !== null} title={st('reverseProxySelectKeyTitle')} onClick={() => void selectProxyFile('key')}><FolderOpen size={16} aria-hidden="true" />{proxyFileSelecting === 'key' ? t('common.processing') : t('config.tls.browse')}</button>
                        </div>
                        <span id="config-reverse-proxy-key-path-error" className="config-field-error" role="alert">{proxyFieldErrors.keyPath}</span>
                      </div>
                    </div>
                  </div>
                )}
              </section>
            )}

            {!searching && activeSubpage === 'routing' ? (
              <>
                <section id="config-native-routing" tabIndex={-1} className="surface-card config-network-section" aria-labelledby="config-routing-section-title">
                  <div className="config-network-section-heading config-section-heading-with-actions">
                    <div className="config-network-section-title"><Route size={16} aria-hidden="true" /><h3 id="config-routing-section-title">{st('nativeRouting')}</h3></div>
                    <div className="config-heading-actions">
                      {sessionRoutingDirty ? <DirtyActions {...dirtyLabels} disabled={routingControlsDisabled} saving={busyAction === 'routing'} onDiscard={discardSessionRoutingDraft} onSave={() => void saveSessionRoutingSettings()} />
                        : busyAction === 'routing' ? <span className="state-pill">{t('common.saving')}</span> : null}
                    </div>
                  </div>
                  {renderFeedback(routingFeedback)}
                  {nativeSectionsPending ? <NativeSkeleton /> : (
                    <div className="config-network-grid">
                      <div className="config-network-field config-network-toggle">
                        <div><span className="config-field-label"><span>{t('config.network.sessionAffinity')}</span><SettingsHelp label={t('config.network.sessionAffinity')}>{t('config.network.sessionAffinityHint')}</SettingsHelp></span></div>
                        <Switch title={t('config.network.sessionAffinity')} aria-label={t('config.network.sessionAffinity')} checked={netDraft.sessionAffinity} disabled={routingControlsDisabled} onChange={(e) => patchNet({ sessionAffinity: e.currentTarget.checked })} />
                      </div>
                      <div className="config-network-field">
                        <span className="config-field-label"><label htmlFor="config-input-config-network-sessionTtl"><Clock3 size={15} aria-hidden="true" />{t('config.network.sessionTtl')}</label><SettingsHelp label={t('config.network.sessionTtl')}>{t('config.network.sessionTtlHint')}</SettingsHelp></span>
                        <input id="config-input-config-network-sessionTtl" className={`config-network-input ${netErrors.sessionTtl ? 'error' : ''}`} type="text" value={netDraft.sessionTtl} disabled={routingControlsDisabled} placeholder="1h" aria-invalid={Boolean(netErrors.sessionTtl)} aria-describedby={netErrors.sessionTtl ? 'config-network-sessionTtl-format config-network-sessionTtl-error' : 'config-network-sessionTtl-format'} onChange={(e) => patchNet({ sessionTtl: e.currentTarget.value }, { sessionTtl: '' })} />
                        <small id="config-network-sessionTtl-format">{t('config.network.sessionTtlFormat')}</small>
                        <span id="config-network-sessionTtl-error" className="config-field-error" role="alert">{netErrors.sessionTtl}</span>
                      </div>
                      <div className="config-network-field config-network-routing-field">
                        <span className="config-network-label"><Route size={15} aria-hidden="true" />{t('config.routing.title')}<span className="config-inline-status">{st('automatic')}</span></span>
                        <SegmentedControl className="routing-segmented" aria-label={t('config.routing.title')} value={settings?.routingStrategy ?? ''} disabled={routingControlsDisabled}
                          onChange={(strategy) => { if (strategy !== settings?.routingStrategy) void runMutation('routing', () => setCoreRoutingStrategy({ strategy, expected: { routingStrategy: settings?.routingStrategy } }), t('config.notice.routingUpdated'), routingFeedback); }}
                          items={ROUTING_OPTIONS.map((opt) => ({ value: opt.value, title: opt.value, label: opt.value === 'weighted-round-robin' ? templateText(templateMessages.weighted, locale) : t(opt.labelKey) }))} />
                        <small className="sr-only" title={settings?.routingStrategy || undefined}>{loading ? t('common.loading') : settings === null ? t('common.unavailable') : routingStrategyLabel(settings.routingStrategy, t, locale)}</small>
                      </div>
                    </div>
                  )}
                </section>

                <section id="config-native-retry" tabIndex={-1} className="surface-card config-network-section" aria-labelledby="config-retry-section-title">
                  <div className="config-network-section-heading config-section-heading-with-actions">
                    <div className="config-network-section-title"><RefreshCw size={16} aria-hidden="true" /><h3 id="config-retry-section-title">{st('nativeRetry')}</h3></div>
                    <div className="config-heading-actions">
                      {retrySettingsDirty ? <DirtyActions {...dirtyLabels} disabled={retryControlsDisabled} saving={busyAction === 'retry'} onDiscard={discardRetryDraft} onSave={() => void saveRetrySettings()} />
                        : busyAction === 'retry' ? <span className="state-pill">{t('common.saving')}</span> : null}
                    </div>
                  </div>
                  {renderFeedback(retryFeedback)}
                  {nativeSectionsPending ? <NativeSkeleton /> : (
                    <div className="config-network-grid">
                      <CoolingToggle disabledCooling={netDraft.disableCooling} disabled={retryControlsDisabled} onChange={(disableCooling) => patchNet({ disableCooling })} />
                      {retryInputs.map((field) => (
                        <div key={field.id} className="config-network-field">
                          <span className="config-field-label"><label htmlFor={field.id}>{field.label}</label><SettingsHelp label={field.label}>{field.hint}</SettingsHelp></span>
                          <input id={field.id} className={`config-network-input ${netErrors.retry ? 'error' : ''}`} type="text" inputMode="numeric" pattern={field.signed ? '-?[0-9]*' : '[0-9]*'} maxLength={field.signed ? 11 : 10} value={netDraft[field.key]} disabled={retryControlsDisabled} aria-invalid={Boolean(netErrors.retry)}
                            onChange={(e) => { const raw = e.currentTarget.value; patchNet({ [field.key]: field.signed ? `${raw.startsWith('-') ? '-' : ''}${raw.replace(/\D/g, '').slice(0, 10)}` : raw.replace(/\D/g, '').slice(0, 10) }, { retry: '' }); }} />
                        </div>
                      ))}
                    </div>
                  )}
                </section>
              </>
            ) : null}

            {!searching && activeSubpage === 'diagnostics' ? (
              <Suspense fallback={<NativeSkeleton />}>
                <DiagnosticsSubpage settings={settings} draft={logDraft} dirty={loggingSettingsDirty} busy={busyAction === 'logging'} pending={nativeSectionsPending} disabled={diagnosticsControlsDisabled} external={external} canOpenFileManager={capabilities.canOpenFileManager} error={loggingError} feedback={loggingFeedback} onPatch={patchLog} onOpenLogs={() => void handleOpenCoreLogsDirectory()} />
              </Suspense>
            ) : null}

            {!searching && activeSubpage === 'software' ? (
              <Suspense fallback={<NativeSkeleton />}><SoftwareSubpage title={softwareTabTitle} external={external} /></Suspense>
            ) : null}
          </div>

          <div id="config-template-panel" hidden={searching || templateGroups.length === 0}>
            <TemplateConfigSection ref={templateSectionRef} groups={allSettingsTemplateGroups} visibleGroups={templateGroups.map((g) => g.id)} onDirtyGroupsChange={setDirtyTemplateGroups} />
          </div>
          {aliasesVisited ? (
            <div className="surface-card" id="config-native-aliases" tabIndex={-1} role="region" aria-label={t('app.nav.thinkingAliases')} hidden={searching || activeSubpage !== 'aliases'}>
              <Suspense fallback={<NativeSkeleton />}><ThinkingAliasesPage embedded /></Suspense>
            </div>
          ) : null}
          {sensitiveWordsVisited ? (
            <div className="surface-card" id="config-native-sensitive-words" tabIndex={-1} role="region" aria-label={t('config.sensitiveWords.title')} hidden={searching || activeSubpage !== 'sensitiveWords'}>
              <Suspense fallback={<NativeSkeleton />}><SensitiveWordsPage ref={sensitiveWordsRef} active={!searching && activeSubpage === 'sensitiveWords'} onDirtyChange={setSensitiveWordsDirty} /></Suspense>
            </div>
          ) : null}
        </div>

        {dirtyDescriptors.length > 0 ? (
          <div className="surface-card config-sticky-save-bar" role="region" aria-label={st('dirty')} data-theme-surface="overlay">
            <div className="config-sticky-save-summary">
              <span className="config-nav-dirty" aria-hidden="true" />
              <strong>{formatStickySummary(dirtyDescriptors.length, locale)}</strong>
              <div className="config-sticky-save-chips">
                {dirtyDescriptors.map((item) => (
                  <button type="button" key={item.key} className="config-sticky-save-chip" onClick={() => navigateToSetting({ category: item.category, target: item.target })}>{item.label}</button>
                ))}
              </div>
            </div>
            <div className="config-sticky-save-actions">
              <button type="button" className="secondary-button compact-button" disabled={anySaveBusy} onClick={discardAllDirty}>
                {dirtyDescriptors.length > 1 ? stickyMulti.discardAll : t('agents.catalog.discard')}
              </button>
              <button type="button" className="primary-button compact-button config-save-all-button" disabled={anySaveBusy} onClick={() => void saveAllDirty()}>
                <Check size={15} aria-hidden="true" />
                <span>{anySaveBusy ? t('common.saving') : dirtyDescriptors.length > 1 ? stickyMulti.saveAll : t('common.save')}</span>
                <kbd className="config-save-shortcut" aria-hidden="true">Ctrl+S</kbd>
              </button>
            </div>
          </div>
        ) : null}
      </div>

      {(external || !capabilities.canOpenFileManager) && serverLogs !== null && (
        <Dialog title={st('readLogs')} onClose={() => setServerLogs(null)}>
          <pre style={{ maxHeight: '60vh', overflow: 'auto', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>{serverLogs.join('\n') || st('emptyLogs')}</pre>
        </Dialog>
      )}
    </section>
  );
}

function routingStrategyLabel(strategy: string | undefined, t: ReturnType<typeof useI18n>['t'], locale: ReturnType<typeof useI18n>['locale']) {
  if (!strategy) return t('common.loading');
  if (strategy === 'weighted-round-robin') return templateText(templateMessages.weighted, locale);
  const option = ROUTING_OPTIONS.find((item) => item.value === strategy);
  return option ? t(option.labelKey) : strategy;
}
