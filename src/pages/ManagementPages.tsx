import { Notice } from '../components/Notice';
import { copyTextToClipboard } from '../services/clipboard';
import {
  getOAuthStatus, startOAuthLogin, openOAuthUrl, submitOAuthCallback, listOAuthBrowsers,
  loadOAuthBrowserPreference, saveOAuthBrowserPreference, NO_AUTO_OPEN_BROWSER_ID,
} from '../services/oauth';
import type { OAuthBrowserOption } from '../services/oauth';
import { useCallback, useEffect, useRef, useState } from 'react';
import {
  ArrowUpRight,
  ChevronRight,
  FileKey,
  LoaderCircle,
  LogIn,
  Plus,
  Puzzle,
  RefreshCw,
  UserRound,
} from 'lucide-react';
import antigravityIcon from '../assets/icons/antigravity.svg';
import claudeIcon from '../assets/icons/claude.svg';
import codexIcon from '../assets/icons/codex.svg';
import copilotIcon from '../assets/icons/copilot.svg';
import grokIcon from '../assets/icons/grok.svg';
import devinIcon from '../assets/icons/devin.svg';
import kimiIcon from '../assets/icons/kimi-light.svg';
import metaIcon from '../assets/icons/meta.svg';
import { useI18n } from '../i18n';
import { useRuntimeCapabilities } from '../services/platform';
import { FloatingNotice, useAppNotice } from '../appNotice';
import { oauthSubpages, type OAuthSubpage } from '../oauthNavigation';
import {
  changedOAuthAuthFileNames,
  groupOAuthAccountsByProvider,
  snapshotAuthFiles,
  type AuthFileSnapshot,
  type OAuthAccountSummary,
} from '../services/authFiles';
import { managementApi, responseList } from '../services/managementApi';
import { createOAuthLoginSuccessCache } from '../services/oauthLoginState';
import { validateDevinCallback } from '../services/devinOAuth';
import { PageHeader } from '../components/PageHeader';
import { Tabs } from '../components/Tabs';
import { OAuthAccountPreview } from './OAuthAccountPreview';
import { OAuthLoginDialog } from './OAuthLoginDialog';
import { PluginOAuthProviders } from './PluginOAuthProviders';
import { notifyPluginResourcesChanged, PLUGIN_RESOURCES_REFRESH_EVENT } from '../services/pluginResources';
import { VertexLoginCard } from './VertexLoginCard';
import { Select } from '../components/Select';
import { AcpAccessPage } from './AcpAccessPage';

type OAuthProviderId = 'codex' | 'claude' | 'antigravity' | 'kimi' | 'xai' | 'devin' | 'copilot' | 'meta';
type OAuthFlowStatus = 'idle' | 'waiting' | 'success' | 'error';

type OAuthProviderState = {
  url?: string;
  userCode?: string;
  state?: string;
  status: OAuthFlowStatus;
  error?: string;
  polling?: boolean;
  callbackUrl?: string;
  callbackSubmitting?: boolean;
  callbackStatus?: 'success' | 'error';
  callbackError?: string;
  refreshing?: boolean;
};

const oauthProviders = [
  { id: 'codex' as const, name: 'Codex OAuth', icon: codexIcon },
  { id: 'claude' as const, name: 'Claude OAuth', icon: claudeIcon },
  { id: 'antigravity' as const, name: 'Antigravity OAuth', icon: antigravityIcon },
  { id: 'kimi' as const, name: 'Kimi OAuth', icon: kimiIcon },
  { id: 'xai' as const, name: 'xAI OAuth', icon: grokIcon },
  { id: 'devin' as const, name: 'Devin OAuth', icon: devinIcon },
  { id: 'copilot' as const, name: 'GitHub Copilot OAuth', icon: copilotIcon },
  { id: 'meta' as const, name: 'Muse (Meta) OAuth', icon: metaIcon },
];

const OAUTH_CALLBACK_SUPPORTED = new Set<OAuthProviderId>([
  'codex',
  'claude',
  'antigravity',
  'xai',
  'devin',
]);
const BUILTIN_OAUTH_PROVIDER_IDS = oauthProviders.map(provider => provider.id);
const XAI_CALLBACK_URL = 'http://127.0.0.1:56121/callback';
const OAUTH_POLL_INTERVAL_MS = 3000;
const oauthLoginSuccessCache = createOAuthLoginSuccessCache<OAuthProviderId>();

const resolveOAuthBrowserSelection = (
  available: OAuthBrowserOption[],
  preferred: string,
): string => {
  if (preferred === NO_AUTO_OPEN_BROWSER_ID) return preferred;
  if (available.some((browser) => browser.id === preferred)) return preferred;
  return available.find((browser) => browser.id !== 'default')?.id
    ?? available.find((browser) => browser.id === 'default')?.id
    ?? NO_AUTO_OPEN_BROWSER_ID;
};

const cachedOAuthProviderStates = (): Partial<Record<OAuthProviderId, OAuthProviderState>> => (
  oauthLoginSuccessCache.snapshot().reduce<Partial<Record<OAuthProviderId, OAuthProviderState>>>(
    (states, provider) => ({ ...states, [provider]: { status: 'success' } }),
    {},
  )
);

export function OAuthManagementPage() {
  const { t } = useI18n();
  const [activeSubpage, setActiveSubpage] = useState<OAuthSubpage>('login');
  const capabilities = useRuntimeCapabilities();
  const canPickLocalBrowser = capabilities.canOpenLocalBrowser;
  const [browsers, setBrowsers] = useState<OAuthBrowserOption[]>([]);
  const [browsersLoading, setBrowsersLoading] = useState(canPickLocalBrowser);
  const [selectedBrowser, setSelectedBrowser] = useState(loadOAuthBrowserPreference);

  useEffect(() => {
    if (!canPickLocalBrowser) {
      setBrowsersLoading(false);
      return;
    }
    let active = true;
    void listOAuthBrowsers()
      .then((available) => {
        if (!active) return;
        setBrowsers(available);
        setSelectedBrowser((current) => resolveOAuthBrowserSelection(available, current));
      })
      .catch((error) => {
        if (!active) return;
        console.warn('Failed to detect installed browsers', error);
        const fallback = [{ id: 'default', label: 'System Default' }];
        setBrowsers(fallback);
        setSelectedBrowser((current) => resolveOAuthBrowserSelection(fallback, current));
      })
      .finally(() => {
        if (active) setBrowsersLoading(false);
      });
    return () => { active = false; };
  }, [canPickLocalBrowser]);

  useEffect(() => saveOAuthBrowserPreference(selectedBrowser), [selectedBrowser]);

  const openAuthFiles = useCallback((provider?: string) => {
    window.dispatchEvent(
      new CustomEvent('app:navigate', {
        detail: provider ? { page: 'auth-files', provider } : 'auth-files',
      }),
    );
  }, []);

  const openFeaturedPlugins = useCallback(() => {
    window.dispatchEvent(
      new CustomEvent('app:navigate', {
        detail: { page: 'plugins', tab: 'ecpa' },
      }),
    );
  }, []);

  return (
    <section className="page oauth-management-page">
      <PageHeader
        className="oauth-topbar"
        actionsClassName="oauth-topbar-actions"
        title={t('oauth.tabs.label')}
        tabs={
          <Tabs className="oauth-subpage-tabs secondary-page-tabs" aria-label={t('oauth.tabs.label')} value={activeSubpage}
            onChange={setActiveSubpage}
            items={oauthSubpages.map(subpage => ({ value: subpage.id, id: `oauth-subpage-tab-${subpage.id}`, panelId: 'oauth-subpage-panel',
              label: t(subpage.labelKey) }))} />
        }
        actions={activeSubpage === 'login' ? (
          <>
            {canPickLocalBrowser ? (
              <label className="oauth-browser-picker">
                <span>{t('oauth.browser.label')}</span>
                <Select
                  value={selectedBrowser}
                  onChange={(event) => setSelectedBrowser(event.currentTarget.value)}
                  aria-label={t('oauth.browser.label')}
                  disabled={browsersLoading}
                >
                  {browsersLoading ? <option value="">{t('oauth.browser.detecting')}</option> : null}
                  {browsers.map((browser) => (
                    <option value={browser.id} key={browser.id}>
                      {browser.id === 'default' ? t('oauth.browser.systemDefault') : browser.label}
                    </option>
                  ))}
                  <option value={NO_AUTO_OPEN_BROWSER_ID}>{t('oauth.browser.noAutoOpen')}</option>
                </Select>
              </label>
            ) : null}
            <button type="button" className="secondary-button compact-button" onClick={notifyPluginResourcesChanged}>
              <RefreshCw size={15} aria-hidden="true" />{t('common.refresh')}
            </button>
          </>
        ) : undefined}
      />

      <div
        className="oauth-subpage-panel"
        id="oauth-subpage-panel"
        role="tabpanel"
        aria-labelledby={`oauth-subpage-tab-${activeSubpage}`}
      >
        {activeSubpage === 'login' ? (
          <OAuthLoginPage
            onOpenAuthFiles={openAuthFiles}
            onOpenFeaturedPlugins={openFeaturedPlugins}
            selectedBrowser={selectedBrowser}
            browsersLoading={browsersLoading}
          />
        ) : null}
        {activeSubpage === 'acp' ? <AcpAccessPage /> : null}
      </div>
    </section>
  );
}

export function OAuthLoginPage({
  onOpenAuthFiles,
  onOpenFeaturedPlugins,
  selectedBrowser = NO_AUTO_OPEN_BROWSER_ID,
  browsersLoading = false,
}: {
  onOpenAuthFiles?: (provider?: string) => void;
  onOpenFeaturedPlugins?: () => void;
  selectedBrowser?: string;
  browsersLoading?: boolean;
} = {}) {
  const { t } = useI18n();
  const [accounts, setAccounts] = useState<Map<string, OAuthAccountSummary[]> | null>(null);
  const [states, setStates] = useState<Partial<Record<OAuthProviderId, OAuthProviderState>>>(
    cachedOAuthProviderStates,
  );
  const [activeDialogProvider, setActiveDialogProvider] = useState<OAuthProviderId | null>(null);
  const feedback = useAppNotice();
  const { showNotice } = feedback;
  const capabilities = useRuntimeCapabilities();
  const canPickLocalBrowser = capabilities.canOpenLocalBrowser;
  const pollingTimers = useRef<Partial<Record<OAuthProviderId, number>>>({});
  const pollingRequests = useRef<Partial<Record<OAuthProviderId, boolean>>>({});
  const pollingSessions = useRef<Partial<Record<OAuthProviderId, string>>>({});
  const credentialSnapshots = useRef<Partial<Record<OAuthProviderId, AuthFileSnapshot>>>({});
  const loginRequestIds = useRef<Partial<Record<OAuthProviderId, number>>>({});

  const nextLoginRequestId = useCallback((provider: OAuthProviderId) => {
    const next = (loginRequestIds.current[provider] ?? 0) + 1;
    loginRequestIds.current[provider] = next;
    return next;
  }, []);

  const isLatestLoginRequest = useCallback(
    (provider: OAuthProviderId, requestId: number) => loginRequestIds.current[provider] === requestId,
    [],
  );

  const loadAccounts = useCallback(async () => {
    try {
      const payload = await managementApi.get('/credentials');
      setAccounts(groupOAuthAccountsByProvider(responseList(payload, 'files')));
    } catch (error) {
      // Counts are informational; keep the login cards usable while the core is unavailable.
      console.warn('Failed to load saved OAuth accounts', error);
      setAccounts(null);
    }
  }, []);

  useEffect(() => {
    void loadAccounts();
    const refresh = () => void loadAccounts();
    window.addEventListener(PLUGIN_RESOURCES_REFRESH_EVENT, refresh);
    return () => window.removeEventListener(PLUGIN_RESOURCES_REFRESH_EVENT, refresh);
  }, [loadAccounts]);

  const updateProviderState = useCallback(
    (provider: OAuthProviderId, next: Partial<OAuthProviderState>) => {
      setStates((current) => ({
        ...current,
        [provider]: {
          status: 'idle',
          ...(current[provider] ?? {}),
          ...next,
        },
      }));
    },
    [],
  );

  const clearPollingTimer = useCallback((provider: OAuthProviderId) => {
    const timer = pollingTimers.current[provider];
    if (timer !== undefined) window.clearInterval(timer);
    delete pollingSessions.current[provider];
    delete pollingTimers.current[provider];
    delete pollingRequests.current[provider];
  }, []);

  const completeProviderAuth = useCallback(
    (provider: OAuthProviderId) => {
      clearPollingTimer(provider);
      oauthLoginSuccessCache.mark(provider);
      updateProviderState(provider, {
        url: undefined,
        state: undefined,
        userCode: undefined,
        status: 'success',
        error: undefined,
        polling: false,
        callbackUrl: '',
        callbackSubmitting: false,
        callbackStatus: undefined,
        callbackError: undefined,
      });
    },
    [clearPollingTimer, updateProviderState],
  );

  const captureCredentialSnapshot = useCallback(async (provider: OAuthProviderId) => {
    const payload = await managementApi.get('/credentials');
    credentialSnapshots.current[provider] = snapshotAuthFiles(responseList(payload, 'files'));
  }, []);

  const applyDefaultCredentialPriority = useCallback(async (provider: OAuthProviderId) => {
    const before = credentialSnapshots.current[provider];
    delete credentialSnapshots.current[provider];
    if (!before) return;

    const payload = await managementApi.get('/credentials');
    const names = changedOAuthAuthFileNames(before, responseList(payload, 'files'), provider);
    await Promise.all(names.map((name) => managementApi.patch('/credentials/fields', {
      name,
      priority: 0,
    })));
  }, []);

  const startPolling = useCallback(
    (provider: OAuthProviderId, state: string) => {
      clearPollingTimer(provider);
      pollingSessions.current[provider] = state;
      const isCurrent = () => pollingSessions.current[provider] === state;
      const checkStatus = async () => {
        if (pollingRequests.current[provider]) return;
        pollingRequests.current[provider] = true;
        try {
          const result = await getOAuthStatus({ state });
          if (!isCurrent()) return;
          const status = (result.status || '').toLowerCase();
          if (status === 'ok') {
            let priorityError = '';
            try {
              await applyDefaultCredentialPriority(provider);
            } catch (error) {
              priorityError = String(error);
            }
            if (!isCurrent()) return;
            completeProviderAuth(provider);
            void loadAccounts();
            showNotice(
              priorityError
                ? t('oauth.priorityApplyFailed', { error: priorityError })
                : t('oauth.loginSuccess', { provider: providerLabel(provider) }),
              priorityError ? 'error' : 'success',
            );
          } else if (status === 'error') {
            updateProviderState(provider, {
              status: 'error',
              error: result.error || t('oauth.authFailed'),
              polling: false,
            });
            clearPollingTimer(provider);
            showNotice(
              { key: 'oauth.loginFailed', variables: {
                provider: providerLabel(provider),
                detail: result.error ? `: ${result.error}` : '',
              } },
              'error',
            );
          }
        } catch (error) {
          if (!isCurrent()) return;
          updateProviderState(provider, {
            status: 'error',
            error: String(error),
            polling: false,
          });
          clearPollingTimer(provider);
          showNotice(String(error), 'error');
        } finally {
          if (isCurrent()) delete pollingRequests.current[provider];
        }
      };
      pollingTimers.current[provider] = window.setInterval(
        () => void checkStatus(),
        OAUTH_POLL_INTERVAL_MS,
      );
    },
    [applyDefaultCredentialPriority, clearPollingTimer, completeProviderAuth, loadAccounts, showNotice, t, updateProviderState],
  );

  useEffect(() => {
    return () => {
      loginRequestIds.current = {};
      pollingSessions.current = {};
      Object.values(pollingTimers.current).forEach((timer) => {
        if (timer !== undefined) window.clearInterval(timer);
      });
    };
  }, []);

  const startLogin = async (provider: OAuthProviderId, options?: { isRefresh?: boolean }) => {
    const requestId = nextLoginRequestId(provider);
    clearPollingTimer(provider);
    updateProviderState(provider, {
      url: undefined,
      state: undefined,
      userCode: undefined,
      status: 'waiting',
      polling: true,
      refreshing: Boolean(options?.isRefresh),
      error: undefined,
      callbackUrl: '',
      callbackStatus: undefined,
      callbackError: undefined,
    });

    try {
      await captureCredentialSnapshot(provider);
      if (!isLatestLoginRequest(provider, requestId)) return;
      const result = await startOAuthLogin({
        provider,
        browser: canPickLocalBrowser ? selectedBrowser : NO_AUTO_OPEN_BROWSER_ID,
      });
      if (!isLatestLoginRequest(provider, requestId)) {
        if (result.state) {
          void managementApi.delete('/oauth/session', { query: { state: result.state } }).catch(() => undefined);
        }
        return;
      }
      if (!result.state) {
        updateProviderState(provider, {
          url: result.url,
          state: undefined,
          status: 'error',
          error: t('oauth.missingState'),
          polling: false,
          refreshing: false,
        });
        showNotice({ key: 'oauth.missingStatePolling' }, 'error');
        return;
      }

      updateProviderState(provider, {
        url: result.url,
        state: result.state,
        userCode: result.userCode ?? undefined,
        status: 'waiting',
        polling: true,
        refreshing: false,
      });
      startPolling(provider, result.state);

      if (options?.isRefresh) {
        showNotice({ key: 'oauth.dialog.regenerated' }, 'success');
      }
      if (!canPickLocalBrowser && result.url) {
        window.open(result.url, '_blank', 'noopener,noreferrer');
      } else if (!result.opened && (result.openError || selectedBrowser !== NO_AUTO_OPEN_BROWSER_ID)) {
        showNotice(
          result.openError
            ? t('oauth.openFailedDetail', { error: result.openError })
            : t('oauth.openFailed'),
          'info',
        );
      }
    } catch (error) {
      if (!isLatestLoginRequest(provider, requestId)) return;
      delete credentialSnapshots.current[provider];
      updateProviderState(provider, {
        status: 'error',
        error: String(error),
        polling: false,
        refreshing: false,
      });
      showNotice(String(error), 'error');
    }
  };

  const openLoginDialog = (provider: OAuthProviderId) => {
    setActiveDialogProvider(provider);
    void startLogin(provider);
  };

  const closeLoginDialog = () => {
    const provider = activeDialogProvider;
    setActiveDialogProvider(null);
    if (!provider) return;
    nextLoginRequestId(provider);
    const current = states[provider];
    clearPollingTimer(provider);
    if (current?.state && current.status !== 'success') {
      void managementApi.delete('/oauth/session', { query: { state: current.state } }).catch(() => undefined);
    }
    updateProviderState(provider, {
      url: undefined,
      state: undefined,
      userCode: undefined,
      polling: false,
      refreshing: false,
      callbackUrl: '',
      callbackSubmitting: false,
      callbackStatus: undefined,
      callbackError: undefined,
      error: undefined,
      status: current?.status === 'success' ? 'success' : 'idle',
    });
  };

  const refreshLoginLink = async (provider: OAuthProviderId) => {
    const currentState = states[provider]?.state;
    const cancelRequestId = nextLoginRequestId(provider);
    clearPollingTimer(provider);
    updateProviderState(provider, { refreshing: true, error: undefined });
    try {
      if (currentState) {
        await managementApi.delete('/oauth/session', { query: { state: currentState } });
      }
    } catch (error) {
      if (!isLatestLoginRequest(provider, cancelRequestId)) return;
      if (provider === 'devin') {
        updateProviderState(provider, { refreshing: false });
        if (currentState) startPolling(provider, currentState);
        showNotice(String(error), 'error');
        return;
      }
      console.warn('Failed to cancel the previous OAuth session before refreshing', error);
    }
    if (!isLatestLoginRequest(provider, cancelRequestId)) return;
    try {
      await startLogin(provider, { isRefresh: true });
    } finally {
      updateProviderState(provider, { refreshing: false });
    }
  };

  const openAuthUrl = async (url?: string) => {
    if (!url) return;
    try {
      await openOAuthUrl({
        url,
        browser: selectedBrowser === NO_AUTO_OPEN_BROWSER_ID ? 'default' : selectedBrowser,
      });
    } catch (error) {
      showNotice(String(error), 'error');
    }
  };

  const copyAuthUrl = async (url?: string) => {
    if (!url) return;
    try {
      await copyTextToClipboard(url);
      showNotice({ key: 'oauth.linkCopied' }, 'success');
    } catch {
      showNotice({ key: 'oauth.linkCopyFailed' }, 'error');
    }
  };

  const copyDeviceCode = async (code?: string) => {
    if (!code) return;
    try {
      await copyTextToClipboard(code);
      showNotice({ key: 'oauth.deviceCodeCopied' }, 'success');
    } catch {
      showNotice({ key: 'oauth.deviceCodeCopyFailed' }, 'error');
    }
  };

  const submitCallback = async (provider: OAuthProviderId) => {
    const current = states[provider];
    const callbackInput = (current?.callbackUrl || '').trim();
    if (!callbackInput) {
      showNotice(
        provider === 'xai' ? t('oauth.pasteXaiCallback') : t('oauth.pasteCallback'),
        'error',
      );
      return;
    }

    if (provider === 'devin') {
      const error = validateDevinCallback(callbackInput, current?.state);
      if (error) {
        showNotice(t(error === 'state_mismatch' ? 'oauth.devinStateMismatch' : 'oauth.invalidCallback'), 'error');
        return;
      }
    }
    const redirectUrl = resolveCallbackUrl(provider, callbackInput, current?.state);
    if (!redirectUrl) {
      showNotice(
        provider === 'xai'
          ? t('oauth.invalidXaiCallback')
          : t('oauth.invalidCallback'),
        'error',
      );
      return;
    }

    updateProviderState(provider, {
      callbackSubmitting: true,
      callbackStatus: undefined,
      callbackError: undefined,
    });
    try {
      await submitOAuthCallback({ provider, redirectUrl });
      updateProviderState(provider, {
        callbackSubmitting: false,
        callbackStatus: 'success',
      });
      showNotice({ key: 'oauth.callbackSubmittedNotice' }, 'success');
    } catch (error) {
      updateProviderState(provider, {
        callbackSubmitting: false,
        callbackStatus: 'error',
        callbackError: String(error),
      });
      showNotice(String(error), 'error');
    }
  };

  const activeProvider = activeDialogProvider
    ? oauthProviders.find((item) => item.id === activeDialogProvider) ?? null
    : null;
  const activeDialogState = activeProvider
    ? states[activeProvider.id] ?? { status: 'idle' as const }
    : null;

  return (
    <section className="page management-page oauth-login-page">
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
      <Notice
        tone="info"
        variant="box"
        className="oauth-intro"
        title={t('oauth.intro.title')}
        action={(onOpenFeaturedPlugins || onOpenAuthFiles) ? (
          <div className="oauth-intro-actions">
            {onOpenFeaturedPlugins ? (
              <button type="button" className="secondary-button compact-button oauth-intro-action" onClick={() => onOpenFeaturedPlugins()}>
                <Puzzle size={15} aria-hidden="true" />
                {t('oauth.intro.openPlugins')}
              </button>
            ) : null}
            {onOpenAuthFiles ? (
              <button type="button" className="secondary-button compact-button oauth-intro-action" onClick={() => onOpenAuthFiles()}>
                <FileKey size={15} aria-hidden="true" />
                {t('oauth.intro.viewFiles')}
              </button>
            ) : null}
          </div>
        ) : null}
      >
        <p>{t('oauth.intro.body')}</p>
        {!canPickLocalBrowser ? <p>{t('oauth.dialog.headlessHint')}</p> : null}
      </Notice>
      <div className="oauth-grid">
        {oauthProviders.map((provider) => {
          const state = states[provider.id] ?? { status: 'idle' as const };
          const providerAccounts = accounts?.get(provider.id) ?? [];
          const hasAccounts = providerAccounts.length > 0;
          const isDialogActive = activeDialogProvider === provider.id;
          const loginLabel = isDialogActive && state.polling
            ? t('oauth.waitingAuthorization')
            : hasAccounts || state.status === 'success'
              ? t('oauth.addAccount')
              : t('oauth.signIn');
          const LoginIcon = hasAccounts || state.status === 'success' ? Plus : LogIn;

          return (
            <section
              className={`panel surface-panel oauth-card${isDialogActive && state.polling ? ' is-waiting' : ''}${hasAccounts ? ' has-body' : ''}`}
              key={provider.id}
            >
              <div className="oauth-card-head">
                <div className="provider-title-row">
                  <div className="oauth-provider-icon">
                    <img
                      src={provider.icon}
                      alt=""
                      className={provider.id === 'devin' ? 'provider-logo devin-logo' : 'provider-logo'}
                      data-monochrome={provider.id === 'kimi' || provider.id === 'xai' || provider.id === 'copilot' ? 'true' : undefined}
                    />
                  </div>
                  <div className="oauth-provider-meta">
                    <h2 title={provider.name}>{provider.name}</h2>
                    {accounts === null ? null : hasAccounts ? (
                      <button
                        type="button"
                        className="oauth-account-count has-accounts"
                        onClick={() => onOpenAuthFiles?.(provider.id)}
                        disabled={!onOpenAuthFiles}
                        title={t('oauth.accounts.view', { provider: provider.name })}
                      >
                        <UserRound size={12} aria-hidden="true" />
                        {providerAccounts.length === 1
                          ? t('oauth.accounts.one')
                          : t('oauth.accounts.count', { count: providerAccounts.length })}
                        {onOpenAuthFiles ? <ChevronRight size={12} aria-hidden="true" /> : null}
                      </button>
                    ) : (
                      <span className="oauth-account-count">{t('oauth.accounts.none')}</span>
                    )}
                  </div>
                </div>

                <div className="button-row management-card-actions">
                  <button
                    type="button"
                    className="primary-button compact-button"
                    disabled={browsersLoading}
                    aria-haspopup="dialog"
                    title={browsersLoading ? t('oauth.browser.detecting') : undefined}
                    onClick={() => openLoginDialog(provider.id)}
                  >
                    {browsersLoading ? <LoaderCircle size={15} className="spin" aria-hidden="true" /> : <LoginIcon size={15} aria-hidden="true" />}
                    {loginLabel}
                  </button>
                </div>
              </div>

              {hasAccounts ? (
                <div className="oauth-card-body">
                  <OAuthAccountPreview
                    accounts={providerAccounts}
                    providerName={provider.name}
                    onOpenAuthFiles={onOpenAuthFiles ? () => onOpenAuthFiles(provider.id) : undefined}
                  />
                </div>
              ) : null}
            </section>
          );
        })}
        <VertexLoginCard />
        <PluginOAuthProviders
          builtInProviderIds={[...BUILTIN_OAUTH_PROVIDER_IDS, 'vertex']}
          browser={selectedBrowser || 'default'}
          onOpenAuthFiles={onOpenAuthFiles}
        />
        {onOpenFeaturedPlugins ? (
          <section className="surface-dashed oauth-more-plugins-card">
            <div className="oauth-card-head">
              <div className="provider-title-row">
                <div className="oauth-provider-icon">
                  <Puzzle size={20} aria-hidden="true" />
                </div>
                <div className="oauth-provider-meta">
                  <h2 title={t('oauth.morePlugins.title')}>{t('oauth.morePlugins.title')}</h2>
                  <span className="oauth-provider-subtitle" title={t('oauth.morePlugins.subtitle')}>
                    {t('oauth.morePlugins.subtitle')}
                  </span>
                </div>
              </div>
              <div className="button-row management-card-actions">
                <button
                  type="button"
                  className="secondary-button compact-button"
                  onClick={() => onOpenFeaturedPlugins()}
                >
                  {t('oauth.morePlugins.action')}
                  <ArrowUpRight size={15} aria-hidden="true" />
                </button>
              </div>
            </div>
          </section>
        ) : null}
      </div>
      {activeProvider && activeDialogState ? (
        <OAuthLoginDialog
          provider={{
            id: activeProvider.id,
            name: activeProvider.name,
            icon: activeProvider.icon,
            monochrome: activeProvider.id === 'kimi' || activeProvider.id === 'xai' || activeProvider.id === 'copilot',
            devinLogo: activeProvider.id === 'devin',
          }}
          state={activeDialogState}
          canPickLocalBrowser={canPickLocalBrowser}
          canSubmitCallback={OAUTH_CALLBACK_SUPPORTED.has(activeProvider.id)}
          flowHintKey={
            activeProvider.id === 'devin'
              ? 'oauth.devinHint'
              : activeProvider.id === 'copilot'
                ? 'oauth.copilotHint'
                : activeProvider.id === 'meta'
                  ? 'oauth.metaHint'
                  : undefined
          }
          browsersLoading={browsersLoading}
          onClose={closeLoginDialog}
          onRefresh={() => void refreshLoginLink(activeProvider.id)}
          onOpenUrl={() => void openAuthUrl(activeDialogState.url)}
          onCopyUrl={() => void copyAuthUrl(activeDialogState.url)}
          onCopyDeviceCode={() => void copyDeviceCode(activeDialogState.userCode)}
          onCallbackChange={(value) => {
            updateProviderState(activeProvider.id, {
              callbackUrl: value,
              callbackStatus: undefined,
              callbackError: undefined,
            });
          }}
          onSubmitCallback={() => void submitCallback(activeProvider.id)}
        />
      ) : null}
    </section>
  );
}

function providerLabel(provider: OAuthProviderId) {
  return oauthProviders.find((item) => item.id === provider)?.name ?? provider;
}

function isAbsoluteUrl(value: string) {
  try {
    new URL(value);
    return true;
  } catch {
    return false;
  }
}

function readQueryLikeCallbackInput(value: string) {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const queryStart = trimmed.indexOf('?');
  const hashStart = trimmed.indexOf('#');
  const rawParams = queryStart >= 0
    ? trimmed.slice(queryStart + 1)
    : hashStart >= 0
      ? trimmed.slice(hashStart + 1)
      : trimmed;
  if (!/(^|[&#?])(code|state|error)=/i.test(rawParams)) return null;
  return new URLSearchParams(rawParams.replace(/^[?#]/, ''));
}

function buildXaiCallbackUrl(input: string, state?: string) {
  const trimmed = input.trim();
  if (!trimmed) return null;
  if (isAbsoluteUrl(trimmed)) return trimmed;
  const params = readQueryLikeCallbackInput(trimmed);
  if (params) {
    const callbackState = params.get('state')?.trim() || state?.trim();
    if (!callbackState) return null;
    const callbackUrl = new URL(XAI_CALLBACK_URL);
    callbackUrl.searchParams.set('state', callbackState);
    for (const key of ['code', 'error', 'error_description']) {
      const value = params.get(key)?.trim();
      if (value) callbackUrl.searchParams.set(key, value);
    }
    return callbackUrl.toString();
  }
  const code = (trimmed.match(/\bcode\s*[:=]\s*([^\s&]+)/i)?.[1] ?? trimmed).trim();
  const callbackState = state?.trim();
  if (!code || !callbackState) return null;
  const callbackUrl = new URL(XAI_CALLBACK_URL);
  callbackUrl.searchParams.set('code', code);
  callbackUrl.searchParams.set('state', callbackState);
  return callbackUrl.toString();
}

function resolveCallbackUrl(provider: OAuthProviderId, input: string, state?: string) {
  return provider === 'xai' ? buildXaiCallbackUrl(input, state) : input.trim();
}
