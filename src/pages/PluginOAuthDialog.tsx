import { useEffect, useId, useRef, useState } from 'react';
import { CheckCircle2, Copy, ExternalLink, LoaderCircle, LogIn, RefreshCw, X } from 'lucide-react';
import { Dialog } from '../components/Dialog';
import { Notice } from '../components/Notice';
import { Select } from '../components/Select';
import { useI18n } from '../i18n';
import { pluginOAuthText, type PluginOAuthMessage } from '../i18n/pluginOAuth';
import { copyTextToClipboard } from '../services/clipboard';
import { managementApi } from '../services/managementApi';
import { getOAuthStatus, NO_AUTO_OPEN_BROWSER_ID, openOAuthUrl, shouldAutoOpenWebOAuth, startOAuthLogin, submitOAuthCallback } from '../services/oauth';
import { useRuntimeCapabilities } from '../services/platform';
import { pluginsApi, type PluginListEntry } from '../services/plugins';
import { errorMessage } from './PluginShared';
import './PluginOAuthDialog.css';

type Session = { state: string; url: string; code: string; device: boolean; expires: number };
type Phase = 'starting' | 'waiting' | 'success' | 'error';
const MAX_SESSION_MS = 30 * 60 * 1000;

export function PluginOAuthDialog({ plugin, targetProvider, browser = 'default', onClose, onCompleted }: {
  plugin: PluginListEntry; targetProvider?: string; browser?: string; onClose: () => void; onCompleted: () => void;
}) {
  const { t, locale, formatDate } = useI18n();
  const canPick = useRuntimeCapabilities().canOpenLocalBrowser;
  const text = (key: PluginOAuthMessage) => pluginOAuthText(key, locale);
  const id = useId();
  const [attempt, setAttempt] = useState(0);
  const [phase, setPhaseState] = useState<Phase>('starting');
  const [session, setSession] = useState<Session | null>(null);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [callback, setCallback] = useState('');
  const [callbackInvalid, setCallbackInvalid] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [opening, setOpening] = useState(false);
  const [selectedProvider, setSelectedProvider] = useState(() => targetProvider?.trim() || plugin.oauthProvider?.trim() || plugin.oauthProviderEntries?.[0]?.identifier || '');
  const phaseRef = useRef<Phase>('starting'), cbPending = useRef(false), openPending = useRef(false), genRef = useRef(0);
  const dismissRef = useRef<() => void>(() => {}), doneRef = useRef(onCompleted), localeRef = useRef(locale);
  doneRef.current = onCompleted; localeRef.current = locale;
  const setPhase = (v: Phase) => { phaseRef.current = v; setPhaseState(v); };
  const close = () => { dismissRef.current(); onClose(); };
  const provider = selectedProvider.trim();

  useEffect(() => {
    if (targetProvider || !plugin.oauthProviderEntries || plugin.oauthProviderEntries.length <= 1) return;
    let active = true;
    void pluginsApi.getConfig(plugin.id).then(cfg => {
      if (!active) return;
      const site = typeof cfg.site === 'string' ? cfg.site.trim().toLowerCase() : '';
      const matched = site ? plugin.oauthProviderEntries?.find(e => e.identifier.toLowerCase().includes(site) || e.name.toLowerCase().includes(site)) : undefined;
      if (matched && matched.identifier !== selectedProvider) setSelectedProvider(matched.identifier);
    }).catch(() => {});
    return () => { active = false; };
  }, [plugin.id, plugin.oauthProviderEntries, targetProvider]);

  useEffect(() => {
    const gen = ++genRef.current;
    let active = true, terminal = false, completed = false, state = '', pollT: number | undefined, expT: number | undefined;
    const cancelled = new Set<string>();
    const tr = (k: PluginOAuthMessage) => pluginOAuthText(k, localeRef.current);
    const current = () => active && !terminal && genRef.current === gen;
    const clearTimers = () => { window.clearTimeout(pollT); window.clearTimeout(expT); };
    const cancel = (v: string) => { if (v && !cancelled.has(v)) { cancelled.add(v); void managementApi.delete('/oauth/session', { query: { state: v } }).catch(() => {}); } };
    const stop = () => { if (!active) return; active = false; genRef.current += 1; clearTimers(); if (!completed) cancel(state); };
    dismissRef.current = stop;
    setPhase('starting'); setSession(null); setError(''); setNotice(''); setCallback('');
    setCallbackInvalid(false); setSubmitting(false); setOpening(false); cbPending.current = false; openPending.current = false;
    const fail = (r: string) => { if (!current()) return; terminal = true; clearTimers(); setPhase('error'); setError(r); setSubmitting(false); setOpening(false); cancel(state); };
    if (!plugin.supportsOAuth || !plugin.effectiveEnabled || !provider) { fail(tr('unavailable')); return stop; }
    const poll = async () => {
      if (!current()) return;
      try {
        const res = await getOAuthStatus({ state });
        if (!current()) return;
        if (res.status === 'ok') { completed = true; terminal = true; clearTimers(); setPhase('success'); setCallback(''); setNotice(''); setError(''); setSubmitting(false); setOpening(false); doneRef.current(); }
        else if (res.status === 'wait') pollT = window.setTimeout(() => void poll(), 3000);
        else fail(res.status === 'error' ? (res.error || tr('failed')) : tr('failed'));
      } catch (r) { fail(errorMessage(r)); }
    };
    void startOAuthLogin({ provider, browser: canPick ? browser : NO_AUTO_OPEN_BROWSER_ID, pluginProvider: true }).then(res => {
      const st = res.state?.trim() ?? '';
      if (!current()) { cancel(st); return; }
      state = st;
      if (!state) { fail(tr('missingState')); return; }
      try { const u = new URL(res.url); if (u.protocol !== 'http:' && u.protocol !== 'https:') throw new Error(); } catch { fail(tr('invalidUrl')); return; }
      const dur = typeof res.expiresIn === 'number' && Number.isFinite(res.expiresIn) && res.expiresIn > 0 ? Math.min(res.expiresIn * 1000, MAX_SESSION_MS) : MAX_SESSION_MS;
      setSession({ state, url: res.url, code: res.userCode?.trim() ?? '', device: res.flow?.toLowerCase() === 'device' || Boolean(res.userCode), expires: Date.now() + dur });
      setPhase('waiting');
      if (shouldAutoOpenWebOAuth(canPick, browser, res.url)) window.open(res.url, '_blank', 'noopener,noreferrer');
      expT = window.setTimeout(() => fail(tr('expired')), dur);
      pollT = window.setTimeout(() => void poll(), 3000);
    }).catch(r => fail(errorMessage(r)));
    return stop;
  }, [provider, plugin.supportsOAuth, plugin.effectiveEnabled, attempt]);

  const activeSession = () => Boolean(session && phaseRef.current === 'waiting' && Date.now() < session.expires);
  const copy = async (val: string) => { const g = genRef.current; try { await copyTextToClipboard(val); } catch (r) { if (genRef.current === g) setError(errorMessage(r)); } };
  const open = async () => {
    if (!session || !activeSession() || openPending.current) return;
    const g = genRef.current; openPending.current = true; setOpening(true); setError('');
    try { await openOAuthUrl({ url: session.url, browser: browser === NO_AUTO_OPEN_BROWSER_ID ? 'default' : browser }); }
    catch (r) { if (genRef.current === g && phaseRef.current === 'waiting') setError(errorMessage(r)); }
    finally { if (genRef.current === g) { openPending.current = false; setOpening(false); } }
  };
  const submit = async () => {
    if (!session || !activeSession() || cbPending.current) return;
    const redirectUrl = callback.trim();
    try {
      const u = new URL(redirectUrl);
      if (u.searchParams.get('state') !== session.state || !(u.searchParams.get('code')?.trim() || u.searchParams.get('error')?.trim() || u.searchParams.get('error_description')?.trim())) throw new Error();
    } catch { setCallbackInvalid(true); setError(text('callbackInvalid')); return; }
    const g = genRef.current; cbPending.current = true; setSubmitting(true); setCallbackInvalid(false); setError(''); setNotice('');
    try { await submitOAuthCallback({ provider, redirectUrl, pluginProvider: true }); if (genRef.current === g && phaseRef.current === 'waiting') setNotice(text('submitted')); }
    catch (r) { if (genRef.current === g && phaseRef.current === 'waiting') setError(errorMessage(r)); }
    finally { if (genRef.current === g) { cbPending.current = false; setSubmitting(false); } }
  };

  return (
    <Dialog className="config-dialog plugin-oauth-dialog" labelledBy={`${id}-title`} onClose={close} dismissOnBackdrop>
      <header className="config-dialog-heading">
        <div><h2 id={`${id}-title`}><LogIn size={20} />{text('title')}</h2><p>{plugin.metadata?.name || plugin.id}</p></div>
        <button type="button" className="icon-button quiet" onClick={close} aria-label={t('common.close')}><X size={18} /></button>
      </header>
      <div className="plugin-oauth-body">
        <Notice tone={phase === 'error' ? 'error' : phase === 'success' ? 'success' : 'info'} className="plugin-oauth-status"
          icon={phase === 'starting' || phase === 'waiting' ? <LoaderCircle size={18} className="spin" /> : phase === 'success' ? <CheckCircle2 size={18} /> : undefined}>
          {text(phase === 'error' ? 'failed' : phase)}
        </Notice>
        {plugin.oauthProviderEntries && plugin.oauthProviderEntries.length > 1 ? (
          <div className="plugin-oauth-field">
            <label htmlFor={`${id}-entry`}>{text('entry')}</label>
            <Select id={`${id}-entry`} value={provider} disabled={submitting || opening} onChange={e => setSelectedProvider(e.currentTarget.value)}>
              {plugin.oauthProviderEntries.map(e => <option key={e.identifier} value={e.identifier}>{e.name || e.identifier}</option>)}
            </Select>
          </div>
        ) : null}
        {session && phase === 'waiting' ? <>
          <div className="plugin-oauth-field"><label htmlFor={`${id}-link`}>{text('link')}</label><textarea id={`${id}-link`} rows={3} readOnly value={session.url} spellCheck={false} /></div>
          <div className="plugin-oauth-link-actions">
            <button type="button" className="primary-button compact-button" disabled={opening} onClick={() => void open()}>{opening ? <LoaderCircle className="spin" size={16} /> : <ExternalLink size={16} />}{text('open')}</button>
            <button type="button" className="secondary-button compact-button" onClick={() => void copy(session.url)}><Copy size={16} />{text('copy')}</button>
            <button type="button" className="secondary-button compact-button" disabled={opening || submitting} onClick={() => setAttempt(v => v + 1)}><RefreshCw size={15} />{text('refresh')}</button>
          </div>
          {session.code ? <div className="plugin-oauth-code surface-frame surface-muted"><span>{text('code')}</span><strong>{session.code}</strong><p>{text('deviceHint')}</p><button type="button" className="secondary-button compact-button" onClick={() => void copy(session.code)}><Copy size={16} />{text('copyCode')}</button></div> : null}
          {!session.device ? <form onSubmit={e => { e.preventDefault(); void submit(); }} noValidate>
            <div className="plugin-oauth-field">
              <label htmlFor={`${id}-callback`}>{text('callback')}</label>
              <input id={`${id}-callback`} type="url" value={callback} disabled={submitting} autoComplete="off" spellCheck={false} aria-invalid={callbackInvalid} aria-describedby={`${id}-callback-hint`}
                onChange={e => { setCallback(e.currentTarget.value); setCallbackInvalid(false); setError(''); setNotice(''); }} />
              <small id={`${id}-callback-hint`}>{text('callbackHint')}</small>
            </div>
            <button type="submit" className="secondary-button compact-button" disabled={submitting || !callback.trim()}>{submitting ? <LoaderCircle className="spin" size={16} /> : null}{text(submitting ? 'submitting' : 'submit')}</button>
          </form> : null}
          <p className="plugin-oauth-expiry">{text('expires')} {formatDate(session.expires, { hour: '2-digit', minute: '2-digit' })}</p>
        </> : null}
        {error ? <Notice tone="error" variant="text">{error}</Notice> : null}
        {notice ? <Notice tone="success" variant="text">{notice}</Notice> : null}
      </div>
      <footer className="plugin-oauth-footer">
        <button type="button" className="secondary-button compact-button" onClick={close}>{t(phase === 'success' ? 'common.close' : 'common.cancel')}</button>
        {phase === 'error' ? <button type="button" className="primary-button compact-button" onClick={() => setAttempt(v => v + 1)}>{text('retry')}</button> : null}
      </footer>
    </Dialog>
  );
}
