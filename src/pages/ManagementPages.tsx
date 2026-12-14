import { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowUpRight, FileKey, Puzzle, RefreshCw } from 'lucide-react';
import { FloatingNotice, useAppNotice } from '../appNotice';
import antigravityIcon from '../assets/icons/antigravity.svg';
import claudeIcon from '../assets/icons/claude.svg';
import codexIcon from '../assets/icons/codex.svg';
import copilotIcon from '../assets/icons/copilot.svg';
import devinIcon from '../assets/icons/devin.svg';
import grokIcon from '../assets/icons/grok.svg';
import kimiIcon from '../assets/icons/kimi-light.svg';
import metaIcon from '../assets/icons/meta.svg';
import { Notice } from '../components/Notice';
import { PageHeader } from '../components/PageHeader';
import { Select } from '../components/Select';
import { Tabs } from '../components/Tabs';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { oauthSubpages, type OAuthSubpage } from '../oauthNavigation';
import { changedOAuthAuthFileNames, snapshotAuthFiles, type AuthFileSnapshot, type OAuthAccountSummary } from '../services/authFiles';
import { copyTextToClipboard } from '../services/clipboard';
import { validateDevinCallback } from '../services/devinOAuth';
import { managementApi, responseList } from '../services/managementApi';
import {
  getOAuthStatus, listOAuthBrowsers, loadOAuthBrowserPreference, NO_AUTO_OPEN_BROWSER_ID,
  openOAuthUrl, resolveWebOAuthBrowser, saveOAuthBrowserPreference, shouldAutoOpenWebOAuth,
  startOAuthLogin, submitOAuthCallback, type OAuthBrowserOption,
} from '../services/oauth';
import { createOAuthLoginSuccessCache } from '../services/oauthLoginState';
import { useRuntimeCapabilities } from '../services/platform';
import { notifyPluginResourcesChanged, PLUGIN_RESOURCES_REFRESH_EVENT } from '../services/pluginResources';
import { AcpAccessPage } from './AcpAccessPage';
import { OAuthLoginDialog } from './OAuthLoginDialog';
import { PluginOAuthProviders } from './PluginOAuthProviders';
import { fetchOAuthAccounts, OAuthProviderCard } from './PluginShared';
import { VertexLoginCard } from './VertexLoginCard';
import '../styles/oauth-page.css';
import '../styles/providers-shared.css';
import '../styles/responsive-providers.css';

type OAuthProviderId = 'codex' | 'claude' | 'antigravity' | 'kimi' | 'xai' | 'devin' | 'copilot' | 'meta';
type OAuthProviderState = {
  url?: string; userCode?: string; state?: string; status: 'idle' | 'waiting' | 'success' | 'error';
  error?: string; polling?: boolean; callbackUrl?: string; callbackSubmitting?: boolean;
  callbackStatus?: 'success' | 'error'; callbackError?: string; refreshing?: boolean;
};

const oauthProviders: readonly {
  id: OAuthProviderId; name: string; icon: string; monochrome?: boolean; devinLogo?: boolean; supportsCallback?: boolean; flowHintKey?: MessageKey;
}[] = [
  { id: 'codex', name: 'Codex OAuth', icon: codexIcon, supportsCallback: true },
  { id: 'claude', name: 'Claude OAuth', icon: claudeIcon, supportsCallback: true },
  { id: 'antigravity', name: 'Antigravity OAuth', icon: antigravityIcon, supportsCallback: true },
  { id: 'kimi', name: 'Kimi OAuth', icon: kimiIcon, monochrome: true },
  { id: 'xai', name: 'xAI OAuth', icon: grokIcon, monochrome: true, supportsCallback: true },
  { id: 'devin', name: 'Devin OAuth', icon: devinIcon, devinLogo: true, supportsCallback: true, flowHintKey: 'oauth.devinHint' },
  { id: 'copilot', name: 'GitHub Copilot OAuth', icon: copilotIcon, monochrome: true, flowHintKey: 'oauth.copilotHint' },
  { id: 'meta', name: 'Muse (Meta) OAuth', icon: metaIcon, flowHintKey: 'oauth.metaHint' },
];

const BUILTIN_IDS = oauthProviders.map(p => p.id);
const XAI_CALLBACK_URL = 'http://127.0.0.1:56121/callback';
const successCache = createOAuthLoginSuccessCache<OAuthProviderId>();
const CLEAR_FLOW: Partial<OAuthProviderState> = {
  url: undefined, state: undefined, userCode: undefined, error: undefined, polling: false,
  refreshing: false, callbackUrl: '', callbackSubmitting: false, callbackStatus: undefined, callbackError: undefined,
};
const resolveBrowser = (list: OAuthBrowserOption[], pref: string) =>
  pref === NO_AUTO_OPEN_BROWSER_ID || list.some(b => b.id === pref)
    ? pref : list.find(b => b.id !== 'default')?.id ?? list.find(b => b.id === 'default')?.id ?? NO_AUTO_OPEN_BROWSER_ID;
const cachedStates = (): Partial<Record<OAuthProviderId, OAuthProviderState>> =>
  Object.fromEntries(successCache.snapshot().map(p => [p, { status: 'success' as const }]));
const providerLabel = (id: OAuthProviderId) => oauthProviders.find(p => p.id === id)?.name ?? id;

export function OAuthManagementPage() {
  const { t } = useI18n();
  const [subpage, setSubpage] = useState<OAuthSubpage>('login');
  const canPick = useRuntimeCapabilities().canOpenLocalBrowser;
  const [browsers, setBrowsers] = useState<OAuthBrowserOption[]>([]);
  const [loading, setLoading] = useState(canPick);
  const [browser, setBrowser] = useState(loadOAuthBrowserPreference);

  useEffect(() => {
    if (!canPick) { setLoading(false); return; }
    let active = true;
    void listOAuthBrowsers().catch(e => { console.warn('Failed to detect installed browsers', e); return [{ id: 'default', label: 'System Default' }]; })
      .then(list => { if (active) { setBrowsers(list); setBrowser(cur => resolveBrowser(list, cur)); } })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [canPick]);
  useEffect(() => { if (browser) saveOAuthBrowserPreference(browser); }, [browser]);

  const effectiveBrowser = canPick ? browser : resolveWebOAuthBrowser(browser);
  const pickerLabel = t(canPick ? 'oauth.browser.label' : 'oauth.browser.webLabel');

  const nav = useCallback((detail: unknown) => window.dispatchEvent(new CustomEvent('app:navigate', { detail })), []);
  const openAuthFiles = useCallback((provider?: string) => nav(provider ? { page: 'auth-files', provider } : 'auth-files'), [nav]);
  const openFeatured = useCallback(() => nav({ page: 'plugins', tab: 'ecpa' }), [nav]);

  return (
    <section className="page oauth-management-page">
      <PageHeader className="oauth-topbar" actionsClassName="oauth-topbar-actions" title={t('oauth.tabs.label')}
        tabs={<Tabs className="oauth-subpage-tabs secondary-page-tabs" aria-label={t('oauth.tabs.label')} value={subpage} onChange={setSubpage}
          items={oauthSubpages.map(s => ({ value: s.id, id: `oauth-subpage-tab-${s.id}`, panelId: 'oauth-subpage-panel', label: t(s.labelKey) }))} />}
        actions={subpage === 'login' ? <>
          <label className="oauth-browser-picker"><span>{pickerLabel}</span>
            <Select value={effectiveBrowser} onChange={e => setBrowser(e.currentTarget.value)} aria-label={pickerLabel} disabled={canPick && loading}>
              {canPick ? (
                <>
                  {loading ? <option value="">{t('oauth.browser.detecting')}</option> : null}
                  {browsers.map(b => <option value={b.id} key={b.id}>{b.id === 'default' ? t('oauth.browser.systemDefault') : b.label}</option>)}
                  <option value={NO_AUTO_OPEN_BROWSER_ID}>{t('oauth.browser.noAutoOpen')}</option>
                </>
              ) : (
                <>
                  <option value="default">{t('oauth.browser.webAutoOpen')}</option>
                  <option value={NO_AUTO_OPEN_BROWSER_ID}>{t('oauth.browser.webNoAutoOpen')}</option>
                </>
              )}
            </Select>
          </label>
          <button type="button" className="secondary-button compact-button" onClick={notifyPluginResourcesChanged}><RefreshCw size={15} aria-hidden="true" />{t('common.refresh')}</button>
        </> : undefined}
      />
      <div className="oauth-subpage-panel" id="oauth-subpage-panel" role="tabpanel" aria-labelledby={`oauth-subpage-tab-${subpage}`}>
        {subpage === 'login' ? <OAuthLoginPage onOpenAuthFiles={openAuthFiles} onOpenFeaturedPlugins={openFeatured} selectedBrowser={effectiveBrowser} browsersLoading={canPick && loading} /> : <AcpAccessPage />}
      </div>
    </section>
  );
}

export function OAuthLoginPage({
  onOpenAuthFiles, onOpenFeaturedPlugins, selectedBrowser = NO_AUTO_OPEN_BROWSER_ID, browsersLoading = false,
}: {
  onOpenAuthFiles?: (provider?: string) => void; onOpenFeaturedPlugins?: () => void; selectedBrowser?: string; browsersLoading?: boolean;
} = {}) {
  const { t } = useI18n();
  const [accounts, setAccounts] = useState<Map<string, OAuthAccountSummary[]> | null>(null);
  const [states, setStates] = useState<Partial<Record<OAuthProviderId, OAuthProviderState>>>(cachedStates);
  const [activeId, setActiveId] = useState<OAuthProviderId | null>(null);
  const feedback = useAppNotice();
  const { showNotice } = feedback;
  const canPick = useRuntimeCapabilities().canOpenLocalBrowser;
  const timers = useRef<Partial<Record<OAuthProviderId, number>>>({});
  const inFlight = useRef<Partial<Record<OAuthProviderId, boolean>>>({});
  const sessions = useRef<Partial<Record<OAuthProviderId, string>>>({});
  const snapshots = useRef<Partial<Record<OAuthProviderId, AuthFileSnapshot>>>({});
  const reqIds = useRef<Partial<Record<OAuthProviderId, number>>>({});

  const nextReq = useCallback((p: OAuthProviderId) => (reqIds.current[p] = (reqIds.current[p] ?? 0) + 1), []);
  const isLatest = useCallback((p: OAuthProviderId, id: number) => reqIds.current[p] === id, []);
  const loadAccounts = useCallback(async () => { setAccounts(await fetchOAuthAccounts()); }, []);
  const updateState = useCallback((p: OAuthProviderId, next: Partial<OAuthProviderState>) => {
    setStates(cur => ({ ...cur, [p]: { status: 'idle', ...(cur[p] ?? {}), ...next } }));
  }, []);
  const clearTimer = useCallback((p: OAuthProviderId) => {
    if (timers.current[p] !== undefined) window.clearInterval(timers.current[p]);
    delete sessions.current[p]; delete timers.current[p]; delete inFlight.current[p];
  }, []);
  const cancelSession = (state?: string) => { if (state) void managementApi.delete('/oauth/session', { query: { state } }).catch(() => undefined); };

  useEffect(() => {
    void loadAccounts();
    const onRefresh = () => void loadAccounts();
    window.addEventListener(PLUGIN_RESOURCES_REFRESH_EVENT, onRefresh);
    return () => {
      window.removeEventListener(PLUGIN_RESOURCES_REFRESH_EVENT, onRefresh);
      reqIds.current = {}; sessions.current = {};
      Object.values(timers.current).forEach(tm => { if (tm !== undefined) window.clearInterval(tm); });
    };
  }, [loadAccounts]);

  const startPolling = useCallback((p: OAuthProviderId, state: string) => {
    clearTimer(p);
    sessions.current[p] = state;
    const isCurrent = () => sessions.current[p] === state;
    const check = async () => {
      if (inFlight.current[p]) return;
      inFlight.current[p] = true;
      try {
        const res = await getOAuthStatus({ state });
        if (!isCurrent()) return;
        const st = (res.status || '').toLowerCase();
        if (st === 'ok') {
          let prioErr = '';
          const before = snapshots.current[p]; delete snapshots.current[p];
          if (before) {
            try {
              const names = changedOAuthAuthFileNames(before, responseList(await managementApi.get('/credentials'), 'files'), p);
              await Promise.all(names.map(name => managementApi.patch('/credentials/fields', { name, priority: 0 })));
            } catch (e) { prioErr = String(e); }
          }
          if (!isCurrent()) return;
          clearTimer(p); successCache.mark(p); updateState(p, { ...CLEAR_FLOW, status: 'success' }); void loadAccounts();
          showNotice(prioErr ? t('oauth.priorityApplyFailed', { error: prioErr }) : t('oauth.loginSuccess', { provider: providerLabel(p) }), prioErr ? 'error' : 'success');
        } else if (st === 'error') {
          updateState(p, { status: 'error', error: res.error || t('oauth.authFailed'), polling: false }); clearTimer(p);
          showNotice({ key: 'oauth.loginFailed', variables: { provider: providerLabel(p), detail: res.error ? `: ${res.error}` : '' } }, 'error');
        }
      } catch (e) {
        if (!isCurrent()) return;
        updateState(p, { status: 'error', error: String(e), polling: false }); clearTimer(p); showNotice(String(e), 'error');
      } finally { if (isCurrent()) delete inFlight.current[p]; }
    };
    timers.current[p] = window.setInterval(() => void check(), 3000);
  }, [clearTimer, loadAccounts, showNotice, t, updateState]);

  const startLogin = async (p: OAuthProviderId, isRefresh = false) => {
    const reqId = nextReq(p);
    clearTimer(p);
    updateState(p, { ...CLEAR_FLOW, status: 'waiting', polling: true, refreshing: isRefresh });
    try {
      snapshots.current[p] = snapshotAuthFiles(responseList(await managementApi.get('/credentials'), 'files'));
      if (!isLatest(p, reqId)) return;
      const res = await startOAuthLogin({ provider: p, browser: canPick ? selectedBrowser : NO_AUTO_OPEN_BROWSER_ID });
      if (!isLatest(p, reqId)) { cancelSession(res.state ?? undefined); return; }
      if (!res.state) {
        updateState(p, { url: res.url, state: undefined, status: 'error', error: t('oauth.missingState'), polling: false, refreshing: false });
        showNotice({ key: 'oauth.missingStatePolling' }, 'error'); return;
      }
      updateState(p, { url: res.url, state: res.state, userCode: res.userCode ?? undefined, status: 'waiting', polling: true, refreshing: false });
      startPolling(p, res.state);
      if (isRefresh) showNotice({ key: 'oauth.dialog.regenerated' }, 'success');
      if (shouldAutoOpenWebOAuth(canPick, selectedBrowser, res.url)) window.open(res.url, '_blank', 'noopener,noreferrer');
      else if (canPick && !res.opened && (res.openError || selectedBrowser !== NO_AUTO_OPEN_BROWSER_ID)) {
        showNotice(res.openError ? t('oauth.openFailedDetail', { error: res.openError }) : t('oauth.openFailed'), 'info');
      }
    } catch (e) {
      if (!isLatest(p, reqId)) return;
      delete snapshots.current[p];
      updateState(p, { status: 'error', error: String(e), polling: false, refreshing: false }); showNotice(String(e), 'error');
    }
  };

  const closeDialog = () => {
    const p = activeId; setActiveId(null);
    if (!p) return;
    nextReq(p); clearTimer(p);
    const cur = states[p];
    if (cur?.status !== 'success') cancelSession(cur?.state);
    updateState(p, { ...CLEAR_FLOW, status: cur?.status === 'success' ? 'success' : 'idle' });
  };

  const refreshLink = async (p: OAuthProviderId) => {
    const curState = states[p]?.state, cancelReq = nextReq(p);
    clearTimer(p); updateState(p, { refreshing: true, error: undefined });
    try { if (curState) await managementApi.delete('/oauth/session', { query: { state: curState } }); }
    catch (e) {
      if (!isLatest(p, cancelReq)) return;
      if (p === 'devin') { updateState(p, { refreshing: false }); if (curState) startPolling(p, curState); showNotice(String(e), 'error'); return; }
      console.warn('Failed to cancel the previous OAuth session before refreshing', e);
    }
    if (!isLatest(p, cancelReq)) return;
    try { await startLogin(p, true); } finally { updateState(p, { refreshing: false }); }
  };

  const copyNotice = async (val: string | undefined, ok: MessageKey, err: MessageKey) => {
    if (!val) return;
    try { await copyTextToClipboard(val); showNotice({ key: ok }, 'success'); } catch { showNotice({ key: err }, 'error'); }
  };

  const submitCallback = async (p: OAuthProviderId) => {
    const cur = states[p], input = (cur?.callbackUrl || '').trim();
    if (!input) { showNotice(t(p === 'xai' ? 'oauth.pasteXaiCallback' : 'oauth.pasteCallback'), 'error'); return; }
    if (p === 'devin') {
      const err = validateDevinCallback(input, cur?.state);
      if (err) { showNotice(t(err === 'state_mismatch' ? 'oauth.devinStateMismatch' : 'oauth.invalidCallback'), 'error'); return; }
    }
    const redirectUrl = p === 'xai' ? buildXaiCallbackUrl(input, cur?.state) : input;
    if (!redirectUrl) { showNotice(t(p === 'xai' ? 'oauth.invalidXaiCallback' : 'oauth.invalidCallback'), 'error'); return; }
    updateState(p, { callbackSubmitting: true, callbackStatus: undefined, callbackError: undefined });
    try {
      await submitOAuthCallback({ provider: p, redirectUrl });
      updateState(p, { callbackSubmitting: false, callbackStatus: 'success' });
      showNotice({ key: 'oauth.callbackSubmittedNotice' }, 'success');
    } catch (e) {
      updateState(p, { callbackSubmitting: false, callbackStatus: 'error', callbackError: String(e) }); showNotice(String(e), 'error');
    }
  };

  const active = activeId ? oauthProviders.find(p => p.id === activeId) ?? null : null;
  const activeState = active ? states[active.id] ?? { status: 'idle' as const } : null;

  return (
    <section className="page management-page oauth-login-page">
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
      <Notice tone="info" variant="box" className="oauth-intro" title={t('oauth.intro.title')}
        action={(onOpenFeaturedPlugins || onOpenAuthFiles) ? (
          <div className="oauth-intro-actions">
            {onOpenFeaturedPlugins ? <button type="button" className="secondary-button compact-button oauth-intro-action" onClick={() => onOpenFeaturedPlugins()}><Puzzle size={15} aria-hidden="true" />{t('oauth.intro.openPlugins')}</button> : null}
            {onOpenAuthFiles ? <button type="button" className="secondary-button compact-button oauth-intro-action" onClick={() => onOpenAuthFiles()}><FileKey size={15} aria-hidden="true" />{t('oauth.intro.viewFiles')}</button> : null}
          </div>
        ) : null}>
        <p>{t('oauth.intro.body')}</p>
        {!canPick ? <p>{t('oauth.dialog.headlessHint')}</p> : null}
      </Notice>
      <div className="oauth-grid">
        {oauthProviders.map(p => {
          const st = states[p.id] ?? { status: 'idle' as const };
          const list = accounts?.get(p.id) ?? [];
          const waiting = activeId === p.id && Boolean(st.polling);
          const isAdd = list.length > 0 || st.status === 'success';
          return (
            <OAuthProviderCard key={p.id} title={p.name} providerName={p.name}
              icon={<img src={p.icon} alt="" className={p.devinLogo ? 'provider-logo devin-logo' : 'provider-logo'} data-monochrome={p.monochrome ? 'true' : undefined} />}
              accounts={accounts} providerAccounts={list} isWaiting={waiting} actionDisabled={browsersLoading} actionHasPopup actionLoading={browsersLoading}
              actionIsAdd={isAdd} actionTitle={browsersLoading ? t('oauth.browser.detecting') : undefined}
              actionLabel={waiting ? t('oauth.waitingAuthorization') : t(isAdd ? 'oauth.addAccount' : 'oauth.signIn')}
              onAction={() => { setActiveId(p.id); void startLogin(p.id); }}
              onOpenAccounts={onOpenAuthFiles ? () => onOpenAuthFiles(p.id) : undefined} />
          );
        })}
        <VertexLoginCard />
        <PluginOAuthProviders builtInProviderIds={[...BUILTIN_IDS, 'vertex']} browser={selectedBrowser || 'default'} onOpenAuthFiles={onOpenAuthFiles} />
        {onOpenFeaturedPlugins ? (
          <section className="surface-dashed oauth-more-plugins-card">
            <div className="oauth-card-head">
              <div className="provider-title-row">
                <div className="oauth-provider-icon"><Puzzle size={20} aria-hidden="true" /></div>
                <div className="oauth-provider-meta">
                  <h2 title={t('oauth.morePlugins.title')}>{t('oauth.morePlugins.title')}</h2>
                  <span className="oauth-provider-subtitle" title={t('oauth.morePlugins.subtitle')}>{t('oauth.morePlugins.subtitle')}</span>
                </div>
              </div>
              <div className="button-row management-card-actions">
                <button type="button" className="secondary-button compact-button" onClick={() => onOpenFeaturedPlugins()}>{t('oauth.morePlugins.action')}<ArrowUpRight size={15} aria-hidden="true" /></button>
              </div>
            </div>
          </section>
        ) : null}
      </div>
      {active && activeState ? (
        <OAuthLoginDialog provider={{ id: active.id, name: active.name, icon: active.icon, monochrome: active.monochrome, devinLogo: active.devinLogo }}
          state={activeState} canPickLocalBrowser={canPick} canSubmitCallback={Boolean(active.supportsCallback)} flowHintKey={active.flowHintKey}
          browsersLoading={browsersLoading} onClose={closeDialog} onRefresh={() => void refreshLink(active.id)}
          onOpenUrl={() => { if (activeState.url) void openOAuthUrl({ url: activeState.url, browser: selectedBrowser === NO_AUTO_OPEN_BROWSER_ID ? 'default' : selectedBrowser }).catch(e => showNotice(String(e), 'error')); }}
          onCopyUrl={() => void copyNotice(activeState.url, 'oauth.linkCopied', 'oauth.linkCopyFailed')}
          onCopyDeviceCode={() => void copyNotice(activeState.userCode, 'oauth.deviceCodeCopied', 'oauth.deviceCodeCopyFailed')}
          onCallbackChange={v => updateState(active.id, { callbackUrl: v, callbackStatus: undefined, callbackError: undefined })}
          onSubmitCallback={() => void submitCallback(active.id)} />
      ) : null}
    </section>
  );
}

function buildXaiCallbackUrl(input: string, state?: string) {
  const s = input.trim();
  if (!s) return null;
  try { new URL(s); return s; } catch { /* not absolute */ }
  const idx = s.indexOf('?') >= 0 ? s.indexOf('?') : s.indexOf('#');
  const raw = idx >= 0 ? s.slice(idx + 1) : s;
  const url = new URL(XAI_CALLBACK_URL);
  if (/(^|[&#?])(code|state|error)=/i.test(raw)) {
    const p = new URLSearchParams(raw.replace(/^[?#]/, ''));
    const st = p.get('state')?.trim() || state?.trim();
    if (!st) return null;
    url.searchParams.set('state', st);
    for (const k of ['code', 'error', 'error_description']) { const v = p.get(k)?.trim(); if (v) url.searchParams.set(k, v); }
    return url.toString();
  }
  const code = (s.match(/\bcode\s*[:=]\s*([^\s&]+)/i)?.[1] ?? s).trim(), st = state?.trim();
  if (!code || !st) return null;
  url.searchParams.set('code', code); url.searchParams.set('state', st);
  return url.toString();
}
