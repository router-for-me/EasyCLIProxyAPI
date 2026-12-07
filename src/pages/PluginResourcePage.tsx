import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { ChevronLeft, ExternalLink, RefreshCw } from 'lucide-react';
import { Notice } from '../components/Notice';
import { useOverlayOpen } from '../components/useOverlayOpen';
import { useI18n } from '../i18n';
import { pluginText } from '../i18n/plugins';
import { useRuntimeCapabilities } from '../services/platform';
import type { PluginNavEntry } from '../services/pluginNavigation';
import {
  EMPTY_BOUNDS, effectiveBounds, hidePluginWebview, newWebviewToken, resolvePluginEntryPath,
  roundBounds, setPluginWebviewBounds, showPluginWebview, type WebviewBounds,
} from '../services/pluginWebview';
import { errorMessage } from './PluginShared';
import './PluginResourcePage.css';

function PluginResourceShell({ label, hostRef, error, loading, onRetry, children }: {
  label: string; hostRef?: RefObject<HTMLDivElement | null>; error: string; loading: boolean;
  onRetry: () => void; children?: ReactNode;
}) {
  const { t, locale } = useI18n();
  return (
    <section className="page plugin-resource-page">
      <h1 className="sr-only">{label}</h1>
      <div ref={hostRef} className="plugin-resource-host">
        {error ? (
          <Notice tone="error" icon={false} className="plugin-error plugin-banner" action={
            <button type="button" className="secondary-button" onClick={onRetry}>{pluginText('retry', locale)}</button>
          }>{error}</Notice>
        ) : (<>
          {loading ? <p className="plugin-resource-status" role="status">{t('common.loading')}</p> : null}
          {children}
        </>)}
      </div>
    </section>
  );
}

function WebPluginFramePage({ entry, reloadToken }: { entry: PluginNavEntry; reloadToken: number }) {
  const { locale } = useI18n();
  const pt = (key: Parameters<typeof pluginText>[0]) => pluginText(key, locale);
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const [entryPath, setEntryPath] = useState('');
  const [frameKey, setFrameKey] = useState(0);
  const [attempt, setAttempt] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    let cancelled = false;
    setLoaded(false); setError('');
    resolvePluginEntryPath({ pluginId: entry.pluginID, menuIndex: entry.menuIndex })
      .then(path => { if (!cancelled) { setEntryPath(path); setFrameKey(v => v + 1); } })
      .catch(reason => { if (!cancelled) setError(errorMessage(reason)); });
    return () => { cancelled = true; };
  }, [entry.pluginID, entry.menuIndex, reloadToken, attempt]);

  const toolbarActions = [
    { key: 'pageBack' as const, icon: <ChevronLeft size={15} aria-hidden="true" />, onClick: () => { try { iframeRef.current?.contentWindow?.history.back(); } catch {} } },
    { key: 'pageReload' as const, icon: <RefreshCw size={14} aria-hidden="true" />, onClick: () => { try { iframeRef.current?.contentWindow?.location.reload(); } catch { setFrameKey(v => v + 1); } } },
    { key: 'openExternal' as const, icon: <ExternalLink size={14} aria-hidden="true" />, onClick: () => { if (entryPath) window.open(entryPath, '_blank', 'noopener,noreferrer'); } },
  ];

  return (
    <PluginResourceShell label={entry.label} error={error} loading={!loaded} onRetry={() => setAttempt(v => v + 1)}>
      {entryPath ? <>
        <iframe key={`${entryPath}:${frameKey}`} ref={iframeRef} className="plugin-resource-iframe" src={entryPath} title={entry.label} onLoad={() => setLoaded(true)} />
        <div className="plugin-iframe-toolbar" role="toolbar" aria-label={entry.label}>
          {toolbarActions.map(item => (
            <button key={item.key} type="button" className="plugin-iframe-toolbar-btn" title={pt(item.key)} aria-label={pt(item.key)} onClick={item.onClick}>{item.icon}</button>
          ))}
        </div>
      </> : null}
    </PluginResourceShell>
  );
}

function DesktopPluginWebviewPage({ entry, reloadToken }: { entry: PluginNavEntry; reloadToken: number }) {
  const { locale } = useI18n();
  const pt = (key: Parameters<typeof pluginText>[0]) => pluginText(key, locale);
  const host = useRef<HTMLDivElement>(null);
  const overlay = useOverlayOpen();
  const [bounds, setBounds] = useState<WebviewBounds>(EMPTY_BOUNDS);
  const [attempt, setAttempt] = useState(0);
  const [ready, setReady] = useState(false);
  const [error, setError] = useState('');
  const wanted = effectiveBounds({ active: !error, overlay, bounds });
  const wantedRef = useRef(wanted);
  wantedRef.current = wanted;
  const token = useRef(0);
  const handledReload = useRef(reloadToken);

  const measure = useCallback(() => {
    if (host.current) setBounds(roundBounds(host.current.getBoundingClientRect(), window.innerHeight));
  }, []);

  useLayoutEffect(() => {
    measure();
    const observer = new ResizeObserver(measure);
    if (host.current) observer.observe(host.current);
    observer.observe(document.documentElement);
    window.addEventListener('resize', measure);
    let mq = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
    const onDpi = () => {
      mq.removeEventListener('change', onDpi);
      mq = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      mq.addEventListener('change', onDpi);
      measure();
    };
    mq.addEventListener('change', onDpi);
    return () => { observer.disconnect(); window.removeEventListener('resize', measure); mq.removeEventListener('change', onDpi); };
  }, [measure]);

  useEffect(() => () => { void hidePluginWebview({ token: token.current }).catch(() => undefined); }, []);

  useEffect(() => {
    const reload = handledReload.current !== reloadToken;
    handledReload.current = reloadToken;
    const mine = newWebviewToken();
    token.current = mine;
    let cancelled = false;
    setReady(false); setError('');
    const labels = { back: pt('pageBack'), reload: pt('pageReload'), openExternal: pt('openExternal'), move: pt('pageMove') };
    showPluginWebview({ pluginId: entry.pluginID, menuIndex: entry.menuIndex, bounds: wantedRef.current, labels, reload, token: mine })
      .then(() => { if (!cancelled) setReady(true); })
      .catch(reason => { if (!cancelled) setError(errorMessage(reason)); });
    return () => { cancelled = true; };
  }, [entry.pluginID, entry.menuIndex, reloadToken, attempt, locale]);

  useEffect(() => {
    void setPluginWebviewBounds({ bounds: wanted, token: token.current }).catch(reason => setError(errorMessage(reason)));
  }, [ready, wanted]);

  return <PluginResourceShell label={entry.label} hostRef={host} error={error} loading={!ready} onRetry={() => setAttempt(v => v + 1)} />;
}

export function PluginResourcePage({ entry, reloadToken }: { entry: PluginNavEntry; reloadToken: number }) {
  return useRuntimeCapabilities().supportsNativePluginWebview
    ? <DesktopPluginWebviewPage entry={entry} reloadToken={reloadToken} />
    : <WebPluginFramePage entry={entry} reloadToken={reloadToken} />;
}
