import { useCallback, useEffect, useRef, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { Notice } from '../components/Notice';
import { PluginLogo } from '../components/ProviderLogo';
import { useI18n } from '../i18n';
import { pluginOAuthText } from '../i18n/pluginOAuth';
import { normalizeOAuthProvider, type OAuthAccountSummary } from '../services/authFiles';
import { collectPluginOAuthProviders } from '../services/pluginOAuthProviders';
import { getPluginTitle, PLUGIN_RESOURCES_REFRESH_EVENT } from '../services/pluginResources';
import { getPluginSupport, pluginsApi, type PluginListEntry } from '../services/plugins';
import { PluginOAuthDialog } from './PluginOAuthDialog';
import { fetchOAuthAccounts, OAuthProviderCard } from './PluginShared';
import './PluginOAuthProviders.css';

export function PluginOAuthProviders({ builtInProviderIds, browser = 'default', onOpenAuthFiles }: {
  builtInProviderIds: readonly string[]; browser?: string; onOpenAuthFiles?: (provider?: string) => void;
}) {
  const { t, locale } = useI18n();
  const [plugins, setPlugins] = useState<PluginListEntry[]>([]);
  const [selectedProvider, setSelectedProvider] = useState<string | null>(null);
  const [completed, setCompleted] = useState<Set<string>>(() => new Set());
  const [accounts, setAccounts] = useState<Map<string, OAuthAccountSummary[]> | null>(null);
  const [error, setError] = useState(false);
  const [loading, setLoading] = useState(false);
  const revision = useRef(0);
  const mounted = useRef(false);
  const retryTimer = useRef<number | undefined>(undefined);

  const load = useCallback((force = false) => {
    window.clearTimeout(retryTimer.current);
    const current = ++revision.current;
    setLoading(true); setError(false);
    const active = () => mounted.current && current === revision.current;
    const refresh = async (attempt: number) => {
      try {
        if (attempt === 0) {
          const supported = await getPluginSupport();
          if (!active()) return;
          if (!supported) { setPlugins([]); setSelectedProvider(null); return; }
        }
        const response = await pluginsApi.list(force || attempt > 0 ? { force: true } : undefined);
        if (!active()) return;
        const next = response.pluginsEnabled ? collectPluginOAuthProviders(response.plugins, builtInProviderIds) : [];
        setPlugins(next);
        setSelectedProvider(prev => (next.some(p => p.oauthProvider === prev) ? prev : null));
        if (attempt < 8 && response.pluginsEnabled && response.plugins.some(p => p.path && p.enabled && !p.effectiveEnabled)) {
          retryTimer.current = window.setTimeout(() => { if (active()) void refresh(attempt + 1); }, 1500);
        }
      } catch {
        if (active()) { setPlugins([]); setSelectedProvider(null); setError(true); }
      } finally {
        if (active()) setLoading(false);
      }
    };
    return refresh(0);
  }, [builtInProviderIds]);

  const loadAccounts = useCallback(async () => {
    const next = await fetchOAuthAccounts();
    if (mounted.current) setAccounts(next);
  }, []);

  useEffect(() => {
    mounted.current = true;
    const run = (force: boolean) => { void load(force); void loadAccounts(); };
    run(false);
    const onRefresh = () => run(true);
    window.addEventListener('focus', onRefresh);
    window.addEventListener(PLUGIN_RESOURCES_REFRESH_EVENT, onRefresh);
    return () => {
      mounted.current = false; ++revision.current;
      window.clearTimeout(retryTimer.current);
      window.removeEventListener('focus', onRefresh);
      window.removeEventListener(PLUGIN_RESOURCES_REFRESH_EVENT, onRefresh);
    };
  }, [load, loadAccounts]);

  const selectedPlugin = plugins.find(p => p.oauthProvider === selectedProvider);
  return <>
    {error && (
      <Notice tone="error" icon={false} className="plugin-oauth-provider-status" action={
        <button type="button" className="secondary-button" disabled={loading} onClick={() => void load(true)}>
          <RefreshCw size={16} aria-hidden="true" />{t('common.refresh')}
        </button>
      }>{pluginOAuthText('loadFailed', locale)}</Notice>
    )}
    {plugins.map(plugin => {
      const provider = plugin.oauthProvider!;
      const authorized = completed.has(provider);
      const providerAccounts = accounts?.get(normalizeOAuthProvider(provider)) ?? [];
      const pluginTitle = getPluginTitle(plugin);
      const hasAdd = providerAccounts.length > 0 || authorized;
      return (
        <OAuthProviderCard key={provider}
          title={pluginOAuthText('providerTitle', locale).replace('{name}', pluginTitle)}
          icon={<PluginLogo src={plugin.logo || plugin.metadata?.logo} size={22} />}
          accounts={accounts} providerAccounts={providerAccounts} providerName={pluginTitle}
          authorized={authorized} actionIsAdd={hasAdd} actionLabel={t(hasAdd ? 'oauth.addAccount' : 'oauth.signIn')}
          onAction={() => setSelectedProvider(provider)}
          onOpenAccounts={onOpenAuthFiles ? () => onOpenAuthFiles(providerAccounts[0]?.provider ?? provider) : undefined}
        />
      );
    })}
    {selectedPlugin && (
      <PluginOAuthDialog key={selectedPlugin.oauthProvider} plugin={selectedPlugin} browser={browser}
        onClose={() => setSelectedProvider(null)}
        onCompleted={() => {
          setCompleted(prev => new Set(prev).add(selectedPlugin.oauthProvider!));
          void loadAccounts();
          window.setTimeout(() => { void loadAccounts(); }, 800);
        }} />
    )}
  </>;
}
