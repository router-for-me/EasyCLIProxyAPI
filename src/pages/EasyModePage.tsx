import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import {
  ArrowLeft,
  ArrowRight,
  Check,
  ChevronDown,
  Copy,
  Download,
  ExternalLink,
  Languages,
  LoaderCircle,
  Play,
  RefreshCw,
  X,
} from 'lucide-react';
import { Checkbox } from '../components/Checkbox';
import { SegmentedControl } from '../components/SegmentedControl';
import { Notice } from '../components/Notice';
import { ThemeSelector } from '../components/ThemeSelector';
import { getOAuthStatus, openOAuthUrl, startOAuthLogin } from '../services/oauth';
import { copyTextToClipboard } from '../services/clipboard';
import { useCoreRuntime } from '../coreRuntime';
import { startCoreProcess } from '../services/coreLifecycle';
import { selectedRemoteEndpoint } from '../services/remoteCpa';
import { managementApi, providerGroupsApi, readString, responseList } from '../services/managementApi';
import { appendNativeProviderGroup } from '../services/providerGroups';
import { providerRowsFromGroups, type ProviderSection } from './ApiAccessPage';
import {
  DEEPSEEK_BASE_URL,
  fetchModels,
  mergeModelOptions,
  normalizeBaseUrl,
  reconcileModelSelection,
  type ModelOption,
  type ModelProvider,
} from '../services/modelService';
import { normalizeProviderProxyUrl } from '../services/providerProxy';
import { normalizeOAuthProvider } from '../services/authFiles';
import { type ThemePreference } from '../theme';
const AgentsPage = lazy(() => import('./AgentsPage').then((m) => ({ default: m.AgentsPage })));
import { languageOptions, useI18n, type AppLocale } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { FloatingNotice, MessageNotice, useAppNotice, type NoticeMessage } from '../appNotice';
import appLogo from '../assets/logo.jpg';
import codexIcon from '../assets/icons/codex.svg';
import claudeIcon from '../assets/icons/claude.svg';
import antigravityIcon from '../assets/icons/antigravity.svg';
import kimiIcon from '../assets/icons/kimi-light.svg';
import grokIcon from '../assets/icons/grok.svg';
import devinIcon from '../assets/icons/devin.svg';
import copilotIcon from '../assets/icons/copilot.svg';
import metaIcon from '../assets/icons/meta.svg';
import openaiIcon from '../assets/icons/openai-light.svg';
import deepseekIcon from '../assets/icons/deepseek.svg';
import geminiIcon from '../assets/icons/gemini.svg';
import vertexIcon from '../assets/icons/vertex.svg';

type AuthMethod = 'oauth' | 'api';
type SetupStep = 1 | 2;
type OAuthProviderId = 'codex' | 'claude' | 'antigravity' | 'kimi' | 'xai' | 'devin' | 'copilot' | 'meta';
type ApiSection = 'openai-compatibility' | 'deepseek' | 'claude' | 'gemini' | 'codex' | 'interactions' | 'vertex' | 'xai' | 'meta';
type ApiManagementSection =
  | 'openai-compatibility' | 'claude-api-key' | 'codex-api-key' | 'gemini-api-key'
  | 'interactions-api-key' | 'vertex-api-key' | 'xai-api-key' | 'meta-api-key';

const OAUTH_PROVIDERS: ReadonlyArray<{ id: OAuthProviderId; name: string; icon: string; descriptionKey: MessageKey; monochrome?: boolean }> = [
  { id: 'codex', name: 'Codex OAuth', icon: codexIcon, descriptionKey: 'easyMode.oauth.providerDesc.codex' },
  { id: 'claude', name: 'Claude OAuth', icon: claudeIcon, descriptionKey: 'easyMode.oauth.providerDesc.claude' },
  { id: 'antigravity', name: 'Antigravity OAuth', icon: antigravityIcon, descriptionKey: 'easyMode.oauth.providerDesc.antigravity' },
  { id: 'kimi', name: 'Kimi OAuth', icon: kimiIcon, descriptionKey: 'easyMode.oauth.providerDesc.kimi', monochrome: true },
  { id: 'xai', name: 'xAI OAuth', icon: grokIcon, descriptionKey: 'easyMode.oauth.providerDesc.xai', monochrome: true },
  { id: 'devin', name: 'Devin OAuth', icon: devinIcon, descriptionKey: 'easyMode.oauth.providerDesc.devin' },
  { id: 'copilot', name: 'GitHub Copilot OAuth', icon: copilotIcon, descriptionKey: 'easyMode.oauth.providerDesc.copilot', monochrome: true },
  { id: 'meta', name: 'Muse (Meta) OAuth', icon: metaIcon, descriptionKey: 'easyMode.oauth.providerDesc.meta' },
];

const API_SECTION_OPTIONS: ReadonlyArray<{
  id: ApiSection;
  managementSection: ApiManagementSection;
  nameKey: MessageKey;
  name?: string;
  provider: ModelProvider;
  defaultBaseUrl: string;
  icon: string;
  monochrome?: boolean;
}> = [
  { id: 'openai-compatibility', managementSection: 'openai-compatibility', nameKey: 'easyMode.api.platformName.openai', provider: 'openai', defaultBaseUrl: '', icon: openaiIcon, monochrome: true },
  { id: 'claude', managementSection: 'claude-api-key', nameKey: 'easyMode.api.platformName.claude', provider: 'claude', defaultBaseUrl: '', icon: claudeIcon },
  { id: 'codex', managementSection: 'codex-api-key', nameKey: 'easyMode.api.platformName.codex', provider: 'codex', defaultBaseUrl: '', icon: codexIcon },
  { id: 'gemini', managementSection: 'gemini-api-key', nameKey: 'easyMode.api.platformName.gemini', provider: 'gemini', defaultBaseUrl: '', icon: geminiIcon },
  { id: 'deepseek', managementSection: 'codex-api-key', nameKey: 'easyMode.api.platformName.deepseek', provider: 'deepseek', defaultBaseUrl: DEEPSEEK_BASE_URL, icon: deepseekIcon },
  { id: 'interactions', managementSection: 'interactions-api-key', nameKey: 'easyMode.api.platformName.gemini', name: 'Gemini Interactions', provider: 'interactions', defaultBaseUrl: 'https://generativelanguage.googleapis.com', icon: geminiIcon },
  { id: 'vertex', managementSection: 'vertex-api-key', nameKey: 'easyMode.api.platformName.gemini', name: 'Vertex AI', provider: 'vertex', defaultBaseUrl: 'https://aiplatform.googleapis.com', icon: vertexIcon },
  { id: 'xai', managementSection: 'xai-api-key', nameKey: 'easyMode.api.platformName.openai', name: 'xAI', provider: 'xai', defaultBaseUrl: 'https://api.x.ai/v1', icon: grokIcon, monochrome: true },
  { id: 'meta', managementSection: 'meta-api-key', nameKey: 'easyMode.api.platformName.openai', name: 'Meta', provider: 'meta', defaultBaseUrl: 'https://api.meta.ai/v1', icon: metaIcon },
];

const API_MANAGEMENT_SECTIONS = [...new Set(API_SECTION_OPTIONS.map((o) => o.managementSection))];
const EMPTY_API_COUNTS: Record<ApiSection, number> = {
  interactions: 0, vertex: 0, xai: 0, meta: 0, 'openai-compatibility': 0, deepseek: 0, claude: 0, gemini: 0, codex: 0,
};

type ApiFormState = {
  section: ApiSection;
  baseUrl: string;
  proxyUrl: string;
  apiKey: string;
  remark: string;
  testing: boolean;
  testedModels: ModelOption[];
  selectedModels: ModelOption[];
  modelsReady: boolean;
  error: NoticeMessage;
  saving: boolean;
};

const INITIAL_API_FORM: ApiFormState = {
  section: 'openai-compatibility',
  baseUrl: '',
  proxyUrl: '',
  apiKey: '',
  remark: '',
  testing: false,
  testedModels: [],
  selectedModels: [],
  modelsReady: false,
  error: '',
  saving: false,
};

type GuideState = {
  active: boolean;
  step: number;
  choice: AuthMethod | null;
  oauthProvider: OAuthProviderId | null;
  oauthCompleted: boolean;
  apiSaved: boolean;
  apiModelsFetched: boolean;
  agentConfigured: boolean;
};

const INITIAL_GUIDE: GuideState = {
  active: false, step: 1, choice: null, oauthProvider: null,
  oauthCompleted: false, apiSaved: false, apiModelsFetched: false, agentConfigured: false,
};

const clamp = (value: number, min: number, max: number) => Math.min(Math.max(value, min), Math.max(min, max));

export function EasyModePage({
  onExit,
  theme,
  setTheme,
  locale,
  setLocale,
}: {
  onExit?: () => void;
  theme?: ThemePreference;
  setTheme?: (theme: ThemePreference) => void;
  locale?: AppLocale;
  setLocale?: (locale: AppLocale) => void;
}) {
  const { t, locale: currentLocale, setLocale: setI18nLocale } = useI18n();
  const { status: coreStatus, publishStatus, refreshStatus } = useCoreRuntime();
  const [startingCore, setStartingCore] = useState(false);
  const remoteActive = Boolean(selectedRemoteEndpoint());
  const coreInstalled = remoteActive || Boolean(coreStatus?.installed);
  const coreReady = remoteActive || Boolean(coreStatus?.ready);
  const coreNotReady = !remoteActive && coreStatus !== null && !coreReady;

  const [activeStep, setActiveStep] = useState<SetupStep>(1);
  const [authMethod, setAuthMethod] = useState<AuthMethod>('oauth');
  const [authFiles, setAuthFiles] = useState<Record<string, unknown>[]>([]);
  const [apiCounts, setApiCounts] = useState<Record<ApiSection, number>>(EMPTY_API_COUNTS);

  const [oauthLoggingIn, setOauthLoggingIn] = useState<OAuthProviderId | null>(null);
  const [oauthAuth, setOauthAuth] = useState<{ provider: OAuthProviderId; url: string } | null>(null);
  const [oauthDeviceCode, setOauthDeviceCode] = useState<{ provider: OAuthProviderId; code: string } | null>(null);
  const oauthFeedback = useAppNotice();
  const { showNotice: showOAuthNotice, clearNotice: clearOAuthNotice } = oauthFeedback;
  const oauthPollTimer = useRef<number | null>(null);
  const oauthGeneration = useRef(0);

  const [api, setApi] = useState<ApiFormState>(INITIAL_API_FORM);
  const apiFeedback = useAppNotice();
  const { showNotice: showApiNotice, clearNotice: clearApiNotice } = apiFeedback;

  const [guide, setGuide] = useState<GuideState>(INITIAL_GUIDE);
  const [spotlightRect, setSpotlightRect] = useState<{ top: number; left: number; width: number; height: number } | null>(null);
  const [guideCardPos, setGuideCardPos] = useState<{ top: number; left: number } | null>(null);
  const guideTooltipRef = useRef<HTMLElement | null>(null);

  const [langMenuOpen, setLangMenuOpen] = useState(false);
  const [themeMenuOpen, setThemeMenuOpen] = useState(false);
  const langMenuRef = useRef<HTMLDivElement>(null);
  const langButtonRef = useRef<HTMLButtonElement>(null);

  const patchApi = (patch: Partial<ApiFormState>) => setApi((prev) => ({ ...prev, ...patch }));
  const patchGuide = (patch: Partial<GuideState>) => setGuide((prev) => ({ ...prev, ...patch }));

  useEffect(() => {
    if (!langMenuOpen) return undefined;
    const onOutside = (e: PointerEvent) => { if (!langMenuRef.current?.contains(e.target as Node)) setLangMenuOpen(false); };
    const onKey = (e: globalThis.KeyboardEvent) => { if (e.key === 'Escape') { setLangMenuOpen(false); langButtonRef.current?.focus(); } };
    document.addEventListener('pointerdown', onOutside);
    document.addEventListener('keydown', onKey);
    return () => { document.removeEventListener('pointerdown', onOutside); document.removeEventListener('keydown', onKey); };
  }, [langMenuOpen]);

  const refreshSourceStatus = useCallback(async () => {
    try {
      const [authPayload, ...sectionResults] = await Promise.all([
        managementApi.get('/credentials'),
        ...API_MANAGEMENT_SECTIONS.map(async (section) => [section, providerRowsFromGroups(section as ProviderSection, await providerGroupsApi.get(section))] as const),
      ]);
      setAuthFiles(responseList(authPayload, 'files'));
      const rowsBySection = Object.fromEntries(sectionResults) as Record<ApiManagementSection, ReturnType<typeof providerRowsFromGroups>>;
      const counts = { ...EMPTY_API_COUNTS };
      for (const option of API_SECTION_OPTIONS) {
        const rows = rowsBySection[option.managementSection];
        const groupIds = new Set<number | undefined>();
        for (const row of rows) {
          if (option.id === 'deepseek' ? row.category === 'deepseek' : option.id === 'codex' ? row.category !== 'deepseek' : true) {
            groupIds.add(row.source?.groupIndex);
          }
        }
        counts[option.id] = groupIds.size;
      }
      setApiCounts(counts);
    } catch (e) {
      console.warn('Failed to refresh source status', e);
    }
  }, []);

  useEffect(() => {
    void refreshSourceStatus();
    return () => {
      ++oauthGeneration.current;
      if (oauthPollTimer.current !== null) window.clearTimeout(oauthPollTimer.current);
    };
  }, [refreshSourceStatus, coreReady]);

  const handleEasyStartCore = async () => {
    if (startingCore) return;
    setStartingCore(true);
    try {
      publishStatus(await startCoreProcess());
      await refreshSourceStatus();
    } catch (error) {
      await refreshStatus();
      showOAuthNotice({ key: 'kernel.notice.actionFailed', variables: { action: t('kernel.action.start'), error: String(error) } }, 'error');
    } finally {
      setStartingCore(false);
    }
  };

  const handleEasyOpenInstall = () => {
    onExit?.();
    window.requestAnimationFrame(() => window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'versions' })));
  };

  const loggedInOAuthSet = useMemo(() => {
    const matched = new Set<OAuthProviderId>();
    for (const file of authFiles) {
      const p = readString(file, 'provider', 'type').toLowerCase();
      if (!p) continue;
      const norm = normalizeOAuthProvider(p);
      if (norm === 'meta' || norm === 'copilot') matched.add(norm);
      for (const id of ['codex', 'claude', 'antigravity', 'kimi', 'xai', 'devin'] as const) {
        if (matched.has(id)) continue;
        if ((id === 'devin' && p === 'cognition') || p.includes(id) || (id === 'codex' && p.includes('openai')) || (id === 'claude' && p.includes('anthropic'))) {
          matched.add(id);
        }
      }
    }
    return matched;
  }, [authFiles]);

  const selectedModelKeys = useMemo(
    () => new Set(api.selectedModels.map((m) => m.name.trim().toLowerCase())),
    [api.selectedModels],
  );

  const apiPlatformItems = useMemo(() => API_SECTION_OPTIONS.map((opt) => ({
    value: opt.id,
    label: (
      <>
        <img className="simple-mode-api-platform-icon" src={opt.icon} data-monochrome={opt.monochrome ? 'true' : undefined} alt="" />
        {opt.name ?? t(opt.nameKey)}
      </>
    ),
  })), [t]);

  const totalLoggedInOAuth = loggedInOAuthSet.size;
  const totalApiProviders = useMemo(() => Object.values(apiCounts).reduce((a, b) => a + b, 0), [apiCounts]);
  const connectedSourceCount = totalLoggedInOAuth + totalApiProviders;
  const hasConnectedSource = connectedSourceCount > 0;
  const guideConnectedSourceCount = Math.max(connectedSourceCount, guide.oauthCompleted || guide.apiSaved ? 1 : 0);
  const apiTestError = typeof api.error === 'string' ? api.error : t(api.error.key, api.error.variables);

  const handleAuthMethodSelect = (method: AuthMethod) => {
    setAuthMethod(method);
    if (guide.active && guide.step === 1) patchGuide({ choice: method });
  };

  const handleStartOAuth = async (provider: OAuthProviderId) => {
    if (guide.active && guide.step === 2) patchGuide({ oauthProvider: provider, oauthCompleted: false });
    const generation = ++oauthGeneration.current;
    if (oauthPollTimer.current !== null) window.clearTimeout(oauthPollTimer.current);
    oauthPollTimer.current = null;
    setOauthAuth(null);
    setOauthDeviceCode(null);
    setOauthLoggingIn(provider);
    clearOAuthNotice();

    const finishOAuth = () => {
      setOauthLoggingIn(null);
      setOauthAuth(null);
      setOauthDeviceCode((cur) => (cur?.provider === provider ? null : cur));
    };

    try {
      const result = await startOAuthLogin({ provider, browser: 'default' });
      if (generation !== oauthGeneration.current) return;
      if (result.url) setOauthAuth({ provider, url: result.url });
      if (!result.state) {
        showOAuthNotice({ key: 'easyMode.notice.oauthStateFailed' }, 'error');
        setOauthLoggingIn(null);
        return;
      }
      if (result.userCode?.trim()) setOauthDeviceCode({ provider, code: result.userCode.trim() });
      if (!result.opened) {
        showOAuthNotice(result.openError ? { key: 'oauth.openFailedDetail', variables: { error: result.openError } } : { key: 'oauth.openFailed' }, 'info');
      }

      const stateKey = result.state;
      const expiry = result.expiresIn;
      const deadline = Date.now() + (typeof expiry === 'number' && Number.isFinite(expiry) && expiry > 0 ? expiry * 1000 : 10 * 60_000);
      let failures = 0;

      const poll = async () => {
        if (generation !== oauthGeneration.current) return;
        if (Date.now() >= deadline) {
          finishOAuth();
          showOAuthNotice({ key: 'easyMode.notice.oauthTimeout' }, 'error');
          return;
        }
        try {
          const pollRes = await getOAuthStatus({ state: stateKey });
          if (generation !== oauthGeneration.current) return;
          failures = 0;
          const status = (pollRes.status || '').toLowerCase();
          if (status === 'ok') {
            finishOAuth();
            showOAuthNotice({ key: 'easyMode.notice.oauthSuccess' }, 'success');
            patchGuide({ oauthCompleted: true });
            void refreshSourceStatus();
            return;
          }
          if (status === 'error') {
            finishOAuth();
            showOAuthNotice(pollRes.error ? { key: 'easyMode.notice.oauthFailedWithReason', variables: { error: pollRes.error } } : { key: 'easyMode.notice.oauthFailed' }, 'error');
            return;
          }
        } catch (error) {
          if (generation !== oauthGeneration.current) return;
          if (++failures >= 3) { finishOAuth(); showOAuthNotice(String(error), 'error'); return; }
        }
        if (generation === oauthGeneration.current) {
          oauthPollTimer.current = window.setTimeout(poll, Math.min(1500 * 2 ** failures, 10_000));
        }
      };
      oauthPollTimer.current = window.setTimeout(poll, 1500);
    } catch (err) {
      if (generation !== oauthGeneration.current) return;
      setOauthLoggingIn(null);
      setOauthDeviceCode((cur) => (cur?.provider === provider ? null : cur));
      showOAuthNotice(String(err), 'error');
    }
  };

  const copyWithNotice = async (text: string, okKey: MessageKey, errKey: MessageKey) => {
    try {
      await copyTextToClipboard(text);
      showOAuthNotice({ key: okKey }, 'success');
    } catch {
      showOAuthNotice({ key: errKey }, 'error');
    }
  };

  const openAuthorizationUrl = async (url: string) => {
    try { await openOAuthUrl({ url, browser: 'default' }); } catch (error) { showOAuthNotice(String(error), 'error'); }
  };

  const handleApiSectionChange = (sec: ApiSection) => {
    const opt = API_SECTION_OPTIONS.find((o) => o.id === sec);
    patchApi({
      section: sec,
      ...(opt ? { baseUrl: opt.defaultBaseUrl } : {}),
      testedModels: [],
      selectedModels: [],
      modelsReady: false,
      error: '',
    });
    clearApiNotice();
    patchGuide({ apiSaved: false, apiModelsFetched: false });
  };

  const handleTestApi = async () => {
    if (!api.baseUrl.trim()) { patchApi({ error: { key: 'easyMode.api.baseUrlRequired' } }); return; }
    if (!api.apiKey.trim()) { patchApi({ error: { key: 'easyMode.api.apiKeyRequired' } }); return; }
    patchApi({ testing: true, error: '' });
    patchGuide({ apiSaved: false });
    const providerType = API_SECTION_OPTIONS.find((o) => o.id === api.section)?.provider ?? 'openai';
    try {
      const models = await fetchModels(providerType, api.baseUrl.trim(), api.apiKey.trim(), undefined, {}, 10000);
      if (models.length > 0) {
        const merged = mergeModelOptions(models);
        const selectedNames = reconcileModelSelection(merged, [], api.selectedModels.map((m) => m.name), api.modelsReady ? 'refresh' : 'initial');
        patchApi({ testedModels: merged, selectedModels: merged.filter((m) => selectedNames.has(m.name.trim().toLowerCase())), modelsReady: true });
        patchGuide({ apiModelsFetched: true });
      } else {
        patchApi({ error: { key: 'easyMode.api.noModelsFound' } });
      }
    } catch (err) {
      patchApi({ error: String(err) });
    } finally {
      patchApi({ testing: false });
    }
  };

  const handleToggleApiModel = (model: ModelOption) => {
    patchGuide({ apiSaved: false });
    const key = model.name.trim().toLowerCase();
    if (!key) return;
    setApi((prev) => {
      const has = prev.selectedModels.some((item) => item.name.trim().toLowerCase() === key);
      return { ...prev, selectedModels: has ? prev.selectedModels.filter((item) => item.name.trim().toLowerCase() !== key) : [...prev.selectedModels, model] };
    });
  };

  const handleSaveApi = async () => {
    if (!api.baseUrl.trim()) { patchApi({ error: { key: 'easyMode.api.baseUrlRequired' } }); return; }
    if (!api.apiKey.trim()) { patchApi({ error: { key: 'easyMode.api.apiKeyRequired' } }); return; }
    if (api.section === 'deepseek' && !api.modelsReady) { patchApi({ error: { key: 'easyMode.api.fetchListFirst' } }); return; }
    if (api.selectedModels.length === 0) { patchApi({ error: { key: 'easyMode.api.modelRequired' } }); return; }
    if (guide.active && guide.step === 2 && authMethod === 'api' && !guide.apiModelsFetched) {
      patchApi({ error: { key: 'easyMode.api.fetchListFirst' } });
      return;
    }
    let proxyUrl: string;
    try { proxyUrl = normalizeProviderProxyUrl(api.proxyUrl); } catch { patchApi({ error: { key: 'apiAccess.error.proxyUrlInvalid' } }); return; }

    patchApi({ saving: true, error: '' });
    clearApiNotice();
    patchGuide({ apiSaved: false });
    try {
      const managementSection = API_SECTION_OPTIONS.find((o) => o.id === api.section)?.managementSection ?? 'openai-compatibility';
      const list = await providerGroupsApi.get(managementSection);
      const newEntry = {
        name: api.remark.trim() || (api.section === 'deepseek' ? 'DeepSeek' : api.section),
        'base-url': normalizeBaseUrl(api.baseUrl.trim()),
        keys: [{ 'api-key': api.apiKey.trim(), ...(proxyUrl ? { 'proxy-url': proxyUrl } : {}) }],
        models: api.selectedModels.map((m) => ({ name: m.name.trim() })),
      };
      await providerGroupsApi.put(managementSection, appendNativeProviderGroup(list, newEntry));
      showApiNotice({ key: 'easyMode.notice.apiSaveSuccess' });
      patchGuide({ apiSaved: true });
      void refreshSourceStatus();
    } catch (err) {
      patchApi({ error: String(err) });
    } finally {
      patchApi({ saving: false });
    }
  };

  const currentTargetId = !guide.active ? null
    : activeStep === 1
      ? (guide.step === 1 ? 'easy-guide-choice-grid' : guide.step === 2 ? (authMethod === 'oauth' ? 'easy-guide-oauth-box' : 'easy-guide-api-box') : 'easy-guide-footer-action')
      : 'easy-guide-agents-panel';

  const updateSpotlightPosition = useCallback(() => {
    if (!guide.active || !currentTargetId) { setSpotlightRect(null); return; }
    const el = document.getElementById(currentTargetId);
    if (!el) { setSpotlightRect(null); return; }
    const rect = el.getBoundingClientRect();
    const next = { top: Math.max(0, rect.top), left: Math.max(0, rect.left), width: rect.width, height: rect.height };
    setSpotlightRect((prev) => (prev && prev.top === next.top && prev.left === next.left && prev.width === next.width && prev.height === next.height ? prev : next));
  }, [guide.active, currentTargetId]);

  useEffect(() => {
    let frame: number | null = null;
    const schedule = () => {
      if (frame !== null) return;
      frame = window.requestAnimationFrame(() => { frame = null; updateSpotlightPosition(); });
    };
    const timer = setTimeout(() => {
      if (currentTargetId) document.getElementById(currentTargetId)?.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
      schedule();
    }, 100);
    window.addEventListener('resize', schedule);
    window.addEventListener('scroll', schedule, { capture: true, passive: true });
    return () => {
      clearTimeout(timer);
      if (frame !== null) window.cancelAnimationFrame(frame);
      window.removeEventListener('resize', schedule);
      window.removeEventListener('scroll', schedule, true);
    };
  }, [currentTargetId, updateSpotlightPosition]);

  useEffect(() => { setGuideCardPos(null); }, [currentTargetId]);

  useLayoutEffect(() => {
    if (!guide.active || !spotlightRect || !guideTooltipRef.current) { setGuideCardPos(null); return; }
    const { width: cw, height: ch } = guideTooltipRef.current.getBoundingClientRect();
    const pad = 16;
    const gap = 18;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const belowTop = spotlightRect.top + spotlightRect.height + gap;
    const aboveTop = spotlightRect.top - ch - gap;
    const targetRight = spotlightRect.left + spotlightRect.width;
    let left = clamp(spotlightRect.left, pad, vw - cw - pad);
    let top: number;
    if (belowTop + ch <= vh - pad) top = belowTop;
    else if (aboveTop >= pad) top = aboveTop;
    else if (targetRight + gap + cw <= vw - pad) { left = targetRight + gap; top = clamp(spotlightRect.top, pad, vh - ch - pad); }
    else if (spotlightRect.left - gap - cw >= pad) { left = spotlightRect.left - cw - gap; top = clamp(spotlightRect.top, pad, vh - ch - pad); }
    else top = clamp(belowTop, pad, vh - ch - pad);
    setGuideCardPos({ top, left });
  }, [authMethod, currentTargetId, guide.active, guide.agentConfigured, guide.apiSaved, guide.oauthCompleted, guide.step, spotlightRect]);

  const guideCanAdvance = guide.step === 1
    ? guide.choice !== null
    : guide.step === 2
      ? (authMethod === 'oauth' ? guide.oauthProvider !== null && guide.oauthCompleted : guide.apiSaved)
      : guide.step === 3
        ? hasConnectedSource || guide.oauthCompleted || guide.apiSaved
        : guide.agentConfigured;

  const handleNextGuideStep = () => {
    if (!guideCanAdvance) return;
    if (guide.step === 1 || guide.step === 2) patchGuide({ step: guide.step + 1 });
    else if (guide.step === 3) { setActiveStep(2); patchGuide({ step: 4 }); }
    else patchGuide({ active: false });
  };

  const handlePrevGuideStep = () => {
    if (guide.step === 4) { setActiveStep(1); patchGuide({ step: 3 }); }
    else if (guide.step > 1) patchGuide({ step: guide.step - 1 });
  };

  const handleGuideToggle = () => {
    if (guide.active) { patchGuide({ active: false }); return; }
    setActiveStep(1);
    setGuide({ ...INITIAL_GUIDE, active: true });
  };

  const activeLocale = locale || currentLocale;
  const currentActiveLang = languageOptions.find((opt) => opt.value === activeLocale) || languageOptions[0];

  const handleLanguageListKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const options = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="option"]'));
    if (!options.length) return;
    const current = options.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0
      : event.key === 'End' ? options.length - 1
        : event.key === 'ArrowDown' ? (Math.max(current, -1) + 1) % options.length
          : (current <= 0 ? options.length : current) - 1;
    event.preventDefault();
    options[next]?.focus();
  };

  const guideBadgeText = guide.step === 1 ? t('easyMode.guide.badgeStep1')
    : guide.step === 2 ? t(authMethod === 'oauth' ? 'easyMode.guide.badgeStep2OAuth' : 'easyMode.guide.badgeStep2Api')
      : guide.step === 3 ? t('easyMode.guide.badgeStep3')
        : t('easyMode.guide.badgeStep4');

  const apiStepTip = guide.apiSaved ? <strong>{t('easyMode.guide.cardStep2ApiSavedTip')}</strong>
    : !api.baseUrl.trim() || !api.apiKey.trim() ? t('easyMode.guide.cardStep2ApiFillTip')
      : !guide.apiModelsFetched || api.testedModels.length === 0 ? t('easyMode.guide.cardStep2ApiFetchTip')
        : api.selectedModels.length === 0 ? t('easyMode.guide.cardStep2ApiSelectTip')
          : <span>{t(api.selectedModels.length === 1 ? 'easyMode.guide.cardStep2ApiSelectedTipOne' : 'easyMode.guide.cardStep2ApiSelectedTip', { count: api.selectedModels.length })}</span>;

  return (
    <section className="page simple-mode-page simple-mode-expanded">
      <h1 className="sr-only">{t('app.nav.easy')}</h1>
      {guide.active ? <div className="guide-dimmed-overlay" /> : null}

      <header className="simple-mode-topbar">
        <div className="simple-mode-topbar-left">
          <div className="simple-mode-brand">
            <img src={appLogo} alt="" className="brand-mark brand-logo" />
            <div className="simple-mode-brand-text">
              <div className="simple-mode-brand-title">
                <strong>EasyCLIProxyAPI</strong>
                <span className="simple-mode-badge">{t('easyMode.badge')}</span>
              </div>
              <span className="simple-mode-brand-sub">{t('easyMode.brandSub')}</span>
            </div>
          </div>
          <button
            type="button"
            className="primary-button compact-button simple-mode-guide-toggle"
            title={guide.active ? t('easyMode.guide.toggleClose') : t('easyMode.guide.toggleOpen')}
            onClick={handleGuideToggle}
          >
            <span>{guide.active ? t('easyMode.guide.buttonRunning') : t('easyMode.guide.button')}</span>
          </button>
        </div>

        <div className="simple-mode-topbar-right">
          {setTheme ? (
            <ThemeSelector value={theme ?? 'light'} onChange={setTheme} open={themeMenuOpen}
              onOpenChange={(open) => { setThemeMenuOpen(open); if (open) setLangMenuOpen(false); }} />
          ) : null}

          <div ref={langMenuRef} className="simple-mode-lang-dropdown">
            <button
              ref={langButtonRef}
              type="button"
              className="simple-mode-lang-btn"
              onClick={() => { setThemeMenuOpen(false); setLangMenuOpen((v) => !v); }}
              title={t('easyMode.language.switch')}
              aria-label={t('easyMode.language.switch')}
              aria-haspopup="listbox"
              aria-expanded={langMenuOpen}
              aria-controls="simple-mode-language-list"
              onKeyDown={(event) => {
                if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
                event.preventDefault();
                setThemeMenuOpen(false);
                setLangMenuOpen(true);
                window.requestAnimationFrame(() => {
                  const options = langMenuRef.current?.querySelectorAll<HTMLButtonElement>('[role="option"]');
                  options?.[event.key === 'ArrowUp' ? options.length - 1 : 0]?.focus();
                });
              }}
            >
              <Languages size={15} />
              <span>{currentActiveLang.nativeLabel}</span>
              <ChevronDown size={13} />
            </button>
            {langMenuOpen ? (
              <div id="simple-mode-language-list" className="simple-mode-lang-menu" data-theme-surface="overlay" role="listbox" aria-label={t('easyMode.language.switch')} onKeyDown={handleLanguageListKeyDown}>
                {languageOptions.map((opt) => (
                  <button
                    key={opt.value}
                    type="button"
                    className={opt.value === activeLocale ? 'selected' : ''}
                    role="option"
                    aria-selected={opt.value === activeLocale}
                    onClick={() => {
                      (setLocale ?? setI18nLocale)(opt.value);
                      setLangMenuOpen(false);
                      window.requestAnimationFrame(() => langButtonRef.current?.focus());
                    }}
                  >
                    <span>{opt.nativeLabel}</span>
                    {opt.value === activeLocale ? <Check size={14} /> : null}
                  </button>
                ))}
              </div>
            ) : null}
          </div>

          <button type="button" className="secondary-button compact-button simple-mode-exit-btn" title={t('easyMode.exitTitle')} onClick={() => onExit?.()}>
            <span>{t('easyMode.exit')}</span>
          </button>
        </div>
      </header>

      <nav className="simple-mode-step-status" aria-label={t('easyMode.steps.label')}>
        <div className="simple-mode-step-status-heading">
          <span>{t('easyMode.steps.label')}</span>
          <strong>{t('easyMode.steps.current', { current: activeStep, total: 2 })}</strong>
        </div>
        <div className="simple-mode-step-status-track">
          <button
            type="button"
            className={`simple-mode-step-status-item${activeStep === 1 ? ' active' : ' complete'}`}
            aria-current={activeStep === 1 ? 'step' : undefined}
            aria-pressed={activeStep === 1}
            disabled={guide.active}
            onClick={() => setActiveStep(1)}
          >
            <span className="simple-mode-step-status-number">{activeStep > 1 ? <Check size={14} aria-hidden="true" /> : '1'}</span>
            <span className="simple-mode-step-status-copy">
              <strong>{t('easyMode.overview.providerTitle')}</strong>
              <small>{t('easyMode.steps.step1Description')}</small>
            </span>
          </button>
          <span className={`simple-mode-step-status-connector${activeStep > 1 ? ' complete' : ''}`} aria-hidden="true" />
          <button
            type="button"
            className={`simple-mode-step-status-item${activeStep === 2 ? ' active' : ''}`}
            aria-current={activeStep === 2 ? 'step' : undefined}
            aria-pressed={activeStep === 2}
            disabled={guide.active || !hasConnectedSource}
            onClick={() => setActiveStep(2)}
          >
            <span className="simple-mode-step-status-number">2</span>
            <span className="simple-mode-step-status-copy">
              <strong>{t('easyMode.overview.agentTitle')}</strong>
              <small>{t('easyMode.steps.step2Description')}</small>
            </span>
          </button>
        </div>
      </nav>

      {activeStep === 1 ? (
        <section className="panel simple-mode-task">
          {coreNotReady ? (
            <Notice
              tone="warn"
              variant="box"
              className="simple-mode-core-banner"
              title={t(coreInstalled ? 'ui.ux.easyCoreStoppedTitle' : 'ui.ux.easyCoreMissingTitle')}
              action={coreInstalled ? (
                <button type="button" className="primary-button compact-button" disabled={startingCore || Boolean(coreStatus?.starting)} onClick={() => void handleEasyStartCore()}>
                  {startingCore || coreStatus?.starting ? <LoaderCircle size={14} className="spin" aria-hidden="true" /> : <Play size={14} aria-hidden="true" />}
                  <span>{t(startingCore || coreStatus?.starting ? 'common.processing' : 'ui.ux.easyStartCoreAction')}</span>
                </button>
              ) : (
                <button type="button" className="primary-button compact-button" onClick={handleEasyOpenInstall}>
                  <Download size={14} aria-hidden="true" />
                  <span>{t('ui.ux.easyInstallCoreAction')}</span>
                </button>
              )}
            >
              <span>{t(coreInstalled ? 'ui.ux.easyCoreStoppedDesc' : 'ui.ux.easyCoreMissingDesc')}</span>
            </Notice>
          ) : null}

          <div className="simple-mode-task-heading">
            <div>
              <h2>{t('easyMode.overview.providerTitle')}</h2>
              <p>{t('easyMode.setup.providerDescription')}</p>
            </div>
          </div>

          <div id="easy-guide-choice-grid" className={`simple-mode-choice-grid${guide.active && guide.step === 1 ? ' guide-focus-highlight' : ''}`}>
            {([
              {
                method: 'oauth' as const,
                title: t('easyMode.oauth.title'),
                desc: t('easyMode.oauth.description'),
                foot: t('easyMode.oauth.supportedProviders'),
                pill: totalLoggedInOAuth > 0
                  ? { cls: 'success', text: t(totalLoggedInOAuth === 1 ? 'easyMode.oauth.accountsLoggedInOne' : 'easyMode.oauth.accountsLoggedIn', { count: totalLoggedInOAuth }) }
                  : { cls: 'neutral', text: t('easyMode.oauth.recommended') },
              },
              {
                method: 'api' as const,
                title: t('easyMode.api.title'),
                desc: t('easyMode.api.description'),
                foot: t('easyMode.api.supportedPlatforms'),
                pill: totalApiProviders > 0
                  ? { cls: 'success', text: t(totalApiProviders === 1 ? 'easyMode.api.platformsConnectedOne' : 'easyMode.api.platformsConnected', { count: totalApiProviders }) }
                  : null,
              },
            ]).map((item) => (
              <button
                key={item.method}
                type="button"
                className={`simple-mode-choice${authMethod === item.method ? ' selected' : ''}`}
                aria-pressed={authMethod === item.method}
                onClick={() => handleAuthMethodSelect(item.method)}
                disabled={guide.active && guide.step !== 1}
              >
                <div className="simple-mode-choice-heading">
                  <div className="simple-mode-choice-title">
                    <strong>{item.title}</strong>
                    {item.pill ? <span className={`state-pill ${item.pill.cls}`}>{item.pill.text}</span> : null}
                  </div>
                </div>
                <span>{item.desc}</span>
                <small>{item.foot}</small>
              </button>
            ))}
          </div>

          {authMethod === 'oauth' ? (
            <div id="easy-guide-oauth-box" className={`simple-mode-embedded-box${guide.active && guide.step === 2 ? ' guide-focus-highlight' : ''}`}>
              <FloatingNotice key={oauthFeedback.revision} notice={oauthFeedback.notice} onDismiss={clearOAuthNotice} />
              <div className="simple-mode-provider-grid">
                {OAUTH_PROVIDERS.map((provider) => {
                  const loggedIn = loggedInOAuthSet.has(provider.id);
                  const isLogging = oauthLoggingIn === provider.id;
                  return (
                    <article key={provider.id} className={`panel simple-mode-provider-card${loggedIn ? ' connected' : ''}`}>
                      <div className="simple-mode-provider-card-head">
                        <div className="simple-mode-provider-logo">
                          <img src={provider.icon} alt="" className={provider.id === 'devin' ? 'devin-logo' : undefined} data-monochrome={provider.monochrome ? 'true' : undefined} />
                        </div>
                        <div className="simple-mode-provider-copy">
                          <strong>{provider.name}</strong>
                          <span>{t(provider.descriptionKey)}</span>
                        </div>
                      </div>

                      {oauthAuth?.provider === provider.id ? (
                        <div className="simple-mode-oauth-authorization">
                          {provider.id === 'meta' || provider.id === 'copilot' ? (
                            <p className="oauth-hint">{t(provider.id === 'copilot' ? 'oauth.copilotHint' : 'oauth.metaHint')}</p>
                          ) : null}
                          <div className="oauth-auth-url-box surface-sunken">
                            <div className="oauth-auth-url-label">{t('oauth.authorizationLink')}</div>
                            <div className="oauth-auth-url-value" title={oauthAuth.url}>{oauthAuth.url}</div>
                            <div className="oauth-auth-url-actions">
                              <button type="button" className="secondary-button compact-button" onClick={() => void copyWithNotice(oauthAuth.url, 'oauth.linkCopied', 'oauth.linkCopyFailed')}>
                                <Copy size={14} aria-hidden="true" />{t('oauth.copyLink')}
                              </button>
                              <button type="button" className="secondary-button compact-button" onClick={() => void openAuthorizationUrl(oauthAuth.url)}>
                                <ExternalLink size={14} aria-hidden="true" />{t('oauth.openLink')}
                              </button>
                            </div>
                          </div>
                          {oauthDeviceCode?.provider === provider.id ? (
                            <div className="simple-mode-device-code">
                              <div className="simple-mode-device-code-label">{t('oauth.deviceCodeLabel')}</div>
                              <code>{oauthDeviceCode.code}</code>
                              <button type="button" className="secondary-button compact-button" onClick={() => void copyWithNotice(oauthDeviceCode.code, 'oauth.deviceCodeCopied', 'oauth.deviceCodeCopyFailed')}>
                                <Copy size={14} aria-hidden="true" />{t('oauth.copyDeviceCode')}
                              </button>
                            </div>
                          ) : null}
                        </div>
                      ) : null}

                      <div className="simple-mode-provider-card-foot">
                        {loggedIn ? (
                          <span className="state-pill success"><Check size={12} style={{ marginRight: 4 }} />{t('easyMode.oauth.loggedIn')}</span>
                        ) : (
                          <span className="state-pill neutral">{t('easyMode.status.notLoggedIn')}</span>
                        )}
                        <button type="button" className={`${loggedIn ? 'secondary-button' : 'primary-button'} small-button`} disabled={isLogging || coreNotReady} onClick={() => void handleStartOAuth(provider.id)}>
                          {isLogging ? (
                            <><LoaderCircle size={14} className="spin" style={{ marginRight: 6 }} />{t('easyMode.oauth.loggingIn')}</>
                          ) : t(loggedIn ? 'easyMode.oauth.relogin' : 'oauth.startLogin')}
                        </button>
                      </div>
                    </article>
                  );
                })}
              </div>
            </div>
          ) : (
            <div id="easy-guide-api-box" className={`simple-mode-embedded-box${guide.active && guide.step === 2 ? ' guide-focus-highlight' : ''}`}>
              <FloatingNotice key={apiFeedback.revision} notice={apiFeedback.notice} onDismiss={clearApiNotice} />
              {apiTestError ? <MessageNotice message={apiTestError} onDismiss={() => patchApi({ error: '' })} /> : null}

              <div className="simple-mode-api-form">
                <SegmentedControl
                  className="simple-mode-api-platforms"
                  aria-label={t('easyMode.api.platform')}
                  value={api.section}
                  onChange={handleApiSectionChange}
                  buttonClassName="secondary-button simple-mode-api-platform"
                  items={apiPlatformItems}
                />

                <div className="simple-mode-field">
                  <label>{t('easyMode.api.name')}</label>
                  <input type="text" className="text-input" value={api.remark}
                    onChange={(e) => { patchApi({ remark: e.target.value }); patchGuide({ apiSaved: false }); }}
                    placeholder={t('easyMode.api.namePlaceholder')} />
                </div>

                <div className="simple-mode-api-fields">
                  <div className="simple-mode-field">
                    <label>{t('easyMode.api.baseUrl')}</label>
                    <input type="text" className="text-input" value={api.baseUrl}
                      onChange={(e) => { patchApi({ baseUrl: e.target.value, modelsReady: false }); patchGuide({ apiModelsFetched: false, apiSaved: false }); }}
                      placeholder="https://..." />
                  </div>
                  <div className="simple-mode-field">
                    <label>{t('easyMode.api.apiKey')}</label>
                    <input type="password" className="text-input" value={api.apiKey}
                      onChange={(e) => { patchApi({ apiKey: e.target.value, modelsReady: false }); patchGuide({ apiModelsFetched: false, apiSaved: false }); }}
                      placeholder="sk-..." />
                  </div>
                </div>

                <div className="simple-mode-field">
                  <label>{t('apiAccess.field.proxyUrl')}</label>
                  <input type="text" className="text-input" value={api.proxyUrl}
                    onChange={(e) => { patchApi({ proxyUrl: e.target.value }); patchGuide({ apiSaved: false }); }}
                    placeholder="socks5://127.0.0.1:1080" />
                </div>

                <div className="simple-mode-api-model-card">
                  {api.testedModels.length === 0 ? (
                    <div className="simple-mode-api-model-fetch">
                      <button type="button" className="secondary-button compact-button simple-mode-api-fetch-button"
                        disabled={coreNotReady || api.testing || !api.baseUrl.trim() || !api.apiKey.trim()}
                        onClick={() => void handleTestApi()}>
                        {api.testing ? <><LoaderCircle size={14} className="spin" style={{ marginRight: 6 }} />{t('easyMode.api.fetchingModels')}</> : t('easyMode.api.fetchModels')}
                      </button>
                    </div>
                  ) : (
                    <>
                      <div className="simple-mode-api-model-heading">
                        <strong>{t('easyMode.api.modelListTitle')}</strong>
                        <button type="button" className="secondary-button compact-button"
                          disabled={api.testing || !api.baseUrl.trim() || !api.apiKey.trim()}
                          onClick={() => void handleTestApi()}>
                          <RefreshCw size={14} className={api.testing ? 'spin' : ''} />
                          {t('common.refresh')}
                        </button>
                      </div>
                      <div className="simple-mode-api-model-selection">
                        <div className="simple-mode-api-model-selection-heading">
                          <span>{api.section === 'deepseek' && !api.modelsReady ? t('easyMode.api.modelListStale') : t('easyMode.api.modelListHint')}</span>
                        </div>
                        <div className="simple-mode-api-model-options">
                          {api.testedModels.map((model) => {
                            const selected = selectedModelKeys.has(model.name.trim().toLowerCase());
                            return (
                              <label className={`simple-mode-api-model-option${selected ? ' selected' : ''}`} key={model.name}>
                                <Checkbox checked={selected} disabled={api.testing} onChange={() => handleToggleApiModel(model)} />
                                <span title={model.name}>{model.name}</span>
                              </label>
                            );
                          })}
                        </div>
                      </div>
                      <div className="simple-mode-api-actions">
                        <button type="button" className="primary-button"
                          disabled={coreNotReady || api.saving || !api.baseUrl.trim() || !api.apiKey.trim() || api.selectedModels.length === 0 || (api.section === 'deepseek' && !api.modelsReady)}
                          onClick={() => void handleSaveApi()}>
                          {t('easyMode.api.saveAndConnect')}
                        </button>
                      </div>
                    </>
                  )}
                </div>
              </div>
            </div>
          )}

          <div id="easy-guide-footer-action" className={`simple-mode-task-footer${guide.active && guide.step === 3 ? ' guide-focus-highlight' : ''}`} style={{ marginTop: 10 }}>
            <div className="simple-mode-selection">
              {hasConnectedSource ? (
                <span style={{ color: 'var(--ui-accent-strong)', fontWeight: 600 }}>
                  {t('easyMode.status.connectedModels', { count: connectedSourceCount })}
                </span>
              ) : (
                <span className="muted">{t('easyMode.status.noModelsYet')}</span>
              )}
            </div>
            <button type="button" className="primary-button" style={{ minHeight: 42, padding: '0 22px' }} disabled={!hasConnectedSource}
              onClick={() => { setActiveStep(2); if (guide.active) patchGuide({ step: 4 }); }}>
              {t('easyMode.navigation.nextAgent')}
              <ArrowRight size={16} style={{ marginLeft: 6 }} />
            </button>
          </div>
        </section>
      ) : (
        <section id="easy-guide-agents-panel" className={`panel simple-mode-task${guide.active && guide.step === 4 ? ' guide-focus-highlight' : ''}`}>
          <Suspense fallback={null}>
            <AgentsPage embedded onConfigurationApplied={() => patchGuide({ agentConfigured: true })} />
          </Suspense>
          <div className="simple-mode-task-footer" style={{ marginTop: 14 }}>
            <button type="button" className="secondary-button" onClick={() => { setActiveStep(1); if (guide.active) patchGuide({ step: 3 }); }}>
              <ArrowLeft size={16} style={{ marginRight: 6 }} />
              {t('easyMode.navigation.back')}
            </button>
            <button type="button" className="primary-button" onClick={() => onExit?.()}>
              {t('ui.ux.easyFinishConsole')}
            </button>
          </div>
        </section>
      )}

      {guide.active && spotlightRect ? (
        <aside
          ref={guideTooltipRef}
          className="guide-interactive-card"
          data-theme-surface="overlay"
          style={{
            top: guideCardPos ? `${guideCardPos.top}px` : '0px',
            left: guideCardPos ? `${guideCardPos.left}px` : '0px',
            visibility: guideCardPos ? 'visible' : 'hidden',
          }}
        >
          <div className="guide-tooltip-header">
            <div className="guide-tooltip-badge"><span>{guideBadgeText}</span></div>
            <button type="button" className="icon-button quiet ghost tiny-button" title={t('easyMode.guide.close')} onClick={() => patchGuide({ active: false })}>
              <X size={15} />
            </button>
          </div>

          <div className="guide-tooltip-body">
            {guide.step === 1 ? (
              <>
                <h4>{t('easyMode.guide.cardStep1Title')}</h4>
                <p>
                  <strong>{t('easyMode.guide.cardStep1OAuth')}</strong>{t('easyMode.guide.cardStep1OAuthDesc')}<br />
                  <strong>{t('easyMode.guide.cardStep1Api')}</strong>{t('easyMode.guide.cardStep1ApiDesc')}
                </p>
                <div className="guide-tooltip-tip">{t(guide.choice ? 'easyMode.guide.cardStep1TipSelected' : 'easyMode.guide.cardStep1TipUnselected')}</div>
              </>
            ) : guide.step === 2 && authMethod === 'oauth' ? (
              <>
                <h4>{t('easyMode.guide.cardStep2OAuthTitle')}</h4>
                <p>
                  {t('easyMode.guide.oauthInstructions', { start: t('oauth.startLogin'), relogin: t('easyMode.oauth.relogin') })}<br />
                  {t('easyMode.guide.oauthCompletion', { signedIn: t('easyMode.oauth.loggedIn') })}
                </p>
                <div className="guide-tooltip-tip">
                  {guide.oauthCompleted && guide.oauthProvider
                    ? <strong>{t('easyMode.guide.cardStep2OAuthSuccessTip', { provider: OAUTH_PROVIDERS.find((p) => p.id === guide.oauthProvider)?.name ?? '' })}</strong>
                    : t('easyMode.guide.cardStep2OAuthWaitTip')}
                </div>
              </>
            ) : guide.step === 2 ? (
              <>
                <h4>{t('easyMode.guide.cardStep2ApiTitle')}</h4>
                <p>
                  {t('easyMode.guide.cardStep2Api1')}<br />
                  {t('easyMode.guide.apiCredentials', { baseUrl: t('easyMode.api.baseUrl'), apiKey: t('easyMode.api.apiKey') })}<br />
                  {t('easyMode.guide.apiModels', { fetch: t('easyMode.api.fetchModels'), save: t('easyMode.api.saveAndConnect') })}
                </p>
                <div className="guide-tooltip-tip">{apiStepTip}</div>
              </>
            ) : guide.step === 3 ? (
              <>
                <h4>{t('easyMode.guide.cardStep3Title')}</h4>
                <p>
                  {t('easyMode.guide.sourcesSummary', { count: guideConnectedSourceCount })}<br />
                  {t('easyMode.guide.sourcesNext', { next: t('easyMode.navigation.nextAgent') })}
                </p>
                <div className="guide-tooltip-tip">{t(guideCanAdvance ? 'easyMode.guide.cardStep3TipReady' : 'easyMode.guide.cardStep3TipPending')}</div>
              </>
            ) : (
              <>
                <h4>{t('easyMode.guide.cardStep4Title')}</h4>
                <p>{t('easyMode.guide.clientSelection')}<br />{t('easyMode.guide.clientApply')}</p>
                <div className="guide-tooltip-tip">{t(guide.agentConfigured ? 'easyMode.guide.cardStep4TipConfigured' : 'easyMode.guide.cardStep4TipPending')}</div>
              </>
            )}
          </div>

          <div className="guide-tooltip-footer">
            <div className="guide-tooltip-step-dots">
              {[1, 2, 3, 4].map((step) => <span key={step} className={`guide-step-dot${guide.step === step ? ' active' : ''}`} aria-hidden="true" />)}
            </div>
            <div className="guide-tooltip-actions">
              {guide.step > 1 ? (
                <button type="button" className="secondary-button small-button guide-btn-sm" onClick={handlePrevGuideStep}>{t('easyMode.navigation.back')}</button>
              ) : null}
              <button type="button" className="primary-button small-button guide-btn-sm" onClick={handleNextGuideStep} disabled={!guideCanAdvance}>
                {t(guide.step === 4 ? 'easyMode.guide.finish' : 'easyMode.navigation.next')}
              </button>
            </div>
          </div>
        </aside>
      ) : null}
    </section>
  );
}
