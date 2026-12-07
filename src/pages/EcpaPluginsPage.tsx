import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, ChevronDown, Download, KeyRound, Puzzle, RefreshCw, TriangleAlert } from 'lucide-react';
import { Button } from '../components/Button';
import { useConfirmation } from '../components/ConfirmationDialog';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { Popover } from '../components/Popover';
import { SearchInput } from '../components/SearchInput';
import { useI18n } from '../i18n';
import { pluginText } from '../i18n/plugins';
import { openExternalUrl } from '../services/appSettings';
import { openConfigManagementField } from '../services/configManagementNavigation';
import { restartCoreProcess } from '../services/coreLifecycle';
import {
  buildEcpaStoreMap, ECPA_REGISTRY_URL, fetchEcpaRegistry, getEcpaPluginDescription,
  isInstallableEcpaEntry, isStoreUpdateAvailable, readEcpaGitHubToken, resolveEcpaStoreEntry, type EcpaPluginEntry,
} from '../services/ecpaPlugins';
import { refreshPluginReleaseVersions } from '../services/pluginReleaseVersions';
import { safePluginWebURL } from '../services/pluginResources';
import { getPluginSupport, pluginsApi, pluginStoreApi, type PluginStoreEntry, type PluginStoreInstallResult, type PluginStoreResponse } from '../services/plugins';
import { PluginInstallDialog } from './PluginInstallDialog';
import { GitHubTokenHint, isGitHubRateLimit } from './PluginRateLimitHint';
import { errorMessage, PluginRestartNotice, PluginStoreCard, useCopiedId, useTagSelection } from './PluginShared';
import './EcpaPluginsPage.css';

type TagFilterProps = {
  allTags: string[]; selectedTags: string[]; onToggle: (tag: string) => void; onClear: () => void;
  label: string; allLabel: string; pickerLabel: string; clearLabel: string; emptyLabel: string;
};

const synthesizeStoreEntry = (p: EcpaPluginEntry & { authRequired?: boolean }): PluginStoreEntry => ({
  storeId: `${ECPA_REGISTRY_URL}#${p.id}`, sourceId: ECPA_REGISTRY_URL, sourceName: 'ECPA', sourceUrl: ECPA_REGISTRY_URL,
  id: p.id, name: p.name, description: p.description, author: p.author, version: p.version, repository: p.repository,
  installType: p.install?.type ?? '', authRequired: p.authRequired ?? false, authConfigured: true, platforms: [],
  logo: p.logo, homepage: p.homepage, license: p.license, tags: p.tags, locales: p.locales, installed: false,
  installedVersion: '', installedSourceId: '', installSourceStatus: '', path: '', configured: false, registered: false,
  enabled: false, effectiveEnabled: false, updateAvailable: false,
});

export function TagFilterRow({ allTags, selectedTags, onToggle, onClear, label, allLabel, pickerLabel, clearLabel, emptyLabel }: TagFilterProps) {
  const [open, setOpen] = useState(false);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const optionsRef = useRef<HTMLDivElement>(null);
  const visibleTags = useMemo(() => {
    const picked = selectedTags.filter(tag => allTags.includes(tag));
    return [...picked, ...allTags.filter(tag => !picked.includes(tag))].slice(0, 6);
  }, [allTags, selectedTags]);

  useEffect(() => {
    if (open) optionsRef.current?.querySelector<HTMLButtonElement>('.ecpa-tag-picker-option.selected')?.scrollIntoView({ block: 'nearest' });
  }, [open, selectedTags]);
  useEffect(() => {
    if (!open) return;
    const frame = window.requestAnimationFrame(() => optionsRef.current?.querySelector<HTMLButtonElement>('.ecpa-tag-picker-option')?.focus());
    return () => window.cancelAnimationFrame(frame);
  }, [open]);

  return (
    <div className="ecpa-tag-bar" role="group" aria-label={label}>
      <button type="button" className={`filter-chip ecpa-tag-chip${selectedTags.length === 0 ? ' active' : ''}`} aria-pressed={selectedTags.length === 0} onClick={onClear}>{allLabel}</button>
      <div className="ecpa-tag-shortcuts">
        {visibleTags.map(tag => {
          const active = selectedTags.includes(tag);
          return <button key={tag} type="button" className={`filter-chip ecpa-tag-chip${active ? ' active' : ''}`} aria-pressed={active} onClick={() => onToggle(tag)}>{active ? <Check size={12} aria-hidden="true" /> : null}{tag}</button>;
        })}
      </div>
      {allTags.length > 0 ? (
        <div className={`ecpa-tag-picker${open ? ' open' : ''}`}>
          <button ref={buttonRef} type="button" className="filter-chip ecpa-tag-picker-trigger" aria-haspopup="dialog" aria-expanded={open} aria-label={pickerLabel} title={pickerLabel} onClick={() => setOpen(v => !v)}>
            <span>{pickerLabel}</span>{selectedTags.length > 0 ? <span className="ecpa-tag-picker-count">{selectedTags.length}</span> : null}<ChevronDown size={13} aria-hidden="true" />
          </button>
          <Popover open={open} onClose={() => setOpen(false)} anchor={buttonRef} className="ecpa-tag-picker-panel" ariaLabel={label} align="end" width={280} maxHeight={420}>
            {allTags.length === 0 ? <p className="ecpa-tag-picker-empty">{emptyLabel}</p> : (
              <div ref={optionsRef} className="ecpa-tag-picker-options" role="group" aria-label={label}>
                {allTags.map(tag => {
                  const active = selectedTags.includes(tag);
                  return (
                    <button key={tag} type="button" role="checkbox" aria-checked={active} className={`ecpa-tag-picker-option${active ? ' selected' : ''}`} title={tag} onClick={() => onToggle(tag)}>
                      <span className="ecpa-tag-picker-check" aria-hidden="true">{active ? <Check size={12} /> : null}</span>
                      <span className="ecpa-tag-picker-label">{tag}</span>
                    </button>
                  );
                })}
              </div>
            )}
            <div className="ecpa-tag-picker-footer"><button type="button" className="link-button muted ecpa-tag-picker-clear" onClick={onClear}>{clearLabel}</button></div>
          </Popover>
        </div>
      ) : null}
    </div>
  );
}

export function PluginResultsBar({
  className, hasActiveFilter, clearFiltersLabel, onClearFilters, resultCountText, ...tagProps
}: TagFilterProps & { className?: string; hasActiveFilter: boolean; clearFiltersLabel: string; onClearFilters: () => void; resultCountText: string }) {
  return (
    <div className={`ecpa-results-bar${className ? ` ${className}` : ''}`}>
      <TagFilterRow {...tagProps} />
      <div className="ecpa-results-meta">
        {hasActiveFilter ? <button type="button" className="link-button muted ecpa-clear-filters" onClick={onClearFilters}>{clearFiltersLabel}</button> : null}
        <span className="ecpa-results-count">{resultCountText}</span>
      </div>
    </div>
  );
}

export function EcpaPluginsPage() {
  const { t, locale } = useI18n();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [supported, setSupported] = useState<boolean | null>(null);
  const [registered, setRegistered] = useState<boolean | null>(null);
  const [storeLoaded, setStoreLoaded] = useState(false);
  const [storeEntries, setStoreEntries] = useState(new Map<string, PluginStoreEntry>());
  const [storeError, setStoreError] = useState('');
  const [registryError, setRegistryError] = useState('');
  const [installEntry, setInstallEntry] = useState<PluginStoreEntry | null>(null);
  const [installRetryId, setInstallRetryId] = useState('');
  const [sourceSwitchId, setSourceSwitchId] = useState('');
  const [installErrors, setInstallErrors] = useState<Record<string, string>>({});
  const [restartRequired, setRestartRequired] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [plugins, setPlugins] = useState<EcpaPluginEntry[]>([]);
  const [tokenInvalid, setTokenInvalid] = useState(false);
  const [search, setSearch] = useState('');
  const token = useMemo(() => readEcpaGitHubToken(), []);
  const { copiedId, copyId } = useCopiedId();
  const mounted = useRef(false), installSynthesized = useRef(false), installAsUpdate = useRef(false);
  const confirmedInstalls = useRef(new Map<string, string>()), storeSeq = useRef(0), searchRef = useRef<HTMLInputElement>(null), initialLoad = useRef(true);

  const applyStoreResult = (result: PluginStoreResponse, seq: number) => {
    if (!mounted.current || seq !== storeSeq.current) return;
    setStoreEntries(buildEcpaStoreMap(result.plugins.map(e => {
      const ver = confirmedInstalls.current.get(e.id);
      return ver === undefined || e.installed ? e : { ...e, installed: true, installedVersion: ver };
    })));
    setStoreError(result.sourceErrors.filter(s => s.sourceUrl === ECPA_REGISTRY_URL).map(s => s.message).join('; '));
  };

  const reloadStore = async () => {
    const seq = ++storeSeq.current;
    let listed: PluginStoreResponse;
    try { listed = await pluginStoreApi.list(); }
    catch (r) { if (mounted.current && seq === storeSeq.current) setStoreLoaded(true); throw r; }
    if (!mounted.current) return;
    setStoreLoaded(true); applyStoreResult(listed, seq);
    try { applyStoreResult(await refreshPluginReleaseVersions(listed), seq); } catch { /* keep registry versions */ }
  };

  const ensureSourceRegistered = async (): Promise<boolean> => {
    const settings = await pluginsApi.getSettings();
    if (mounted.current) setRegistered(true);
    if (settings.storeSources.includes(ECPA_REGISTRY_URL)) return false;
    await pluginsApi.updateSettings({ storeSources: [...settings.storeSources, ECPA_REGISTRY_URL] });
    return true;
  };

  const applyRegistryResult = (res: Awaited<ReturnType<typeof fetchEcpaRegistry>>) => {
    setTokenInvalid(res.tokenInvalid);
    setPlugins(res.registry ? res.registry.plugins : []);
    setRegistryError(res.registry ? '' : pluginText('registryLoadFailed', locale));
  };

  const refreshRegistry = async () => {
    setRefreshing(true);
    try {
      const res = await fetchEcpaRegistry({ token, forceRefresh: true });
      if (!mounted.current) return;
      applyRegistryResult(res); await reloadStore();
    } catch (r) { if (mounted.current) setStoreError(String(r)); }
    finally { if (mounted.current) setRefreshing(false); }
  };

  useEffect(() => {
    let active = true; mounted.current = true;
    const fail = (r: unknown) => { if (active) { setStoreError(String(r)); setStoreLoaded(true); } };
    const listed = reloadStore().catch(fail);
    void getPluginSupport().then(async available => {
      if (!active) return;
      setSupported(available);
      if (!available) { setRegistered(false); setStoreLoaded(true); return; }
      void ensureSourceRegistered().then(changed => { if (changed && mounted.current) void reloadStore().catch(fail); })
        .catch(r => { if (mounted.current) { setRegistered(false); setStoreError(String(r)); } });
      await listed;
    }).catch(fail);
    return () => { active = false; mounted.current = false; storeSeq.current = -1; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    const isFirst = initialLoad.current; initialLoad.current = false;
    void fetchEcpaRegistry({ token, forceRefresh: !isFirst, signal: controller.signal }).then(res => {
      if (!controller.signal.aborted) applyRegistryResult(res);
    });
    return () => controller.abort();
  }, [token, locale]);

  const installed = async (result: PluginStoreInstallResult) => {
    installSynthesized.current = false; installAsUpdate.current = false; setInstallEntry(null);
    if (result.restartRequired) setRestartRequired(true);
    const existing = resolveEcpaStoreEntry(storeEntries, result.id);
    const ver = result.version || existing?.installedVersion || existing?.version || '';
    confirmedInstalls.current.set(result.id, ver);
    setStoreEntries(prev => buildEcpaStoreMap(Array.from(prev.values()).map(e =>
      e.id === result.id ? { ...e, installed: true, installedVersion: ver || e.version, updateAvailable: false } : e)));
    try { await reloadStore(); } catch (r) { if (mounted.current) setStoreError(String(r)); }
  };

  const handleInstallError = async (entry: PluginStoreEntry, err: string) => {
    const surface = (msg: string) => setInstallErrors(prev => ({ ...prev, [entry.id]: msg }));
    const isConflict = err.includes('plugin_store_source_conflict');
    const isMissingSource = installSynthesized.current && (err.includes('plugin_store_registry_failed') || err.includes('plugin_store_source'));
    if (!isConflict && !isMissingSource) { surface(err); return; }
    installSynthesized.current = false; setInstallEntry(null); setInstallRetryId(entry.id);
    if (isConflict) setSourceSwitchId(entry.id);
    surface('');
    try {
      let removedRestart = false;
      if (isConflict) {
        removedRestart = (await pluginsApi.deletePlugin(entry.id)).restartRequired;
        try { applyStoreResult(await pluginStoreApi.list(), storeSeq.current); } catch { /* retry decides */ }
      } else await ensureSourceRegistered();
      const res = await pluginStoreApi.install(entry.id, { sourceId: entry.sourceId, ...(isConflict && installAsUpdate.current ? { version: entry.version } : {}) });
      if ((removedRestart || res.restartRequired) && mounted.current) setRestartRequired(true);
      if (mounted.current) await installed(res);
    } catch (r) { if (mounted.current) surface(errorMessage(r)); }
    finally { if (mounted.current) { setInstallRetryId(''); setSourceSwitchId(''); } }
  };

  const allTags = useMemo(() => Array.from(new Set(plugins.flatMap(p => p.tags).filter(Boolean))), [plugins]);
  const { selectedTags, toggleTag, clearTags } = useTagSelection(allTags);
  const filteredPlugins = useMemo(() => {
    const q = search.trim().toLowerCase();
    return plugins.filter(p =>
      (!selectedTags.length || selectedTags.some(tag => p.tags.includes(tag)))
      && (!q || [p.id, p.name, p.description, getEcpaPluginDescription(p, locale)].join(' ').toLowerCase().includes(q)));
  }, [plugins, search, selectedTags, locale]);
  const clearFilters = () => { setSearch(''); clearTags(); searchRef.current?.focus(); };
  const hasActiveFilter = Boolean(search.trim()) || selectedTags.length > 0;
  const openInstall = (entry: PluginStoreEntry, synth: boolean, asUpdate: boolean) => {
    installSynthesized.current = synth; installAsUpdate.current = asUpdate;
    setInstallErrors(prev => ({ ...prev, [entry.id]: '' })); setInstallEntry(entry);
  };
  const tokenLink = (muted = false) => (
    <button type="button" className={`link-button ecpa-token-settings-link${muted ? ' muted' : ''}`} onClick={() => openConfigManagementField('githubToken')}>
      <KeyRound size={13} aria-hidden="true" />{t('ecpaPlugins.tokenSettings')}
    </button>
  );

  return (
    <div className="ecpa-plugins-page" role="region" aria-label={t('ecpaPlugins.title')}>
      <header className="ecpa-plugins-header">
        <div className="ecpa-plugins-heading"><h1>{t('ecpaPlugins.title')}</h1><span className="ecpa-plugins-total">{t('ecpaPlugins.resultCount', { count: plugins.length })}</span></div>
        <p className="ecpa-plugins-subtitle">{t('ecpaPlugins.subtitle')} {tokenLink(true)}</p>
      </header>
      {(storeError || registryError) && <Notice tone="error">{storeError || registryError}{isGitHubRateLimit(storeError) ? <GitHubTokenHint /> : null}</Notice>}
      {restartRequired && <PluginRestartNotice message={t('ecpaPlugins.restartRequired')} buttonLabel={pluginText('restartButton', locale)} onRestart={async () => {
        if (!await askConfirmation({ title: pluginText('restartButton', locale), message: pluginText('restartConfirm', locale) })) return;
        try { await restartCoreProcess(); if (mounted.current) setRestartRequired(false); }
        catch (r) { if (mounted.current) setStoreError(String(r)); }
      }} />}
      {tokenInvalid ? <Notice tone="warn" className="ecpa-plugin-banner">{t('ecpaPlugins.token.invalid')} {tokenLink()}</Notice> : null}

      <div className="ecpa-plugins-controls">
        <SearchInput ref={searchRef} containerClassName="ecpa-plugin-search" clearButtonClassName="ecpa-plugin-search-clear"
          clearLabel={t('common.clear')} value={search} onChange={setSearch}
          placeholder={t('ecpaPlugins.search')} aria-label={t('ecpaPlugins.search')} title={t('ecpaPlugins.searchHint')} />
        <Button variant="secondary" size="compact" className="ecpa-plugin-refresh" disabled={refreshing}
          icon={<RefreshCw size={15} aria-hidden="true" />} onClick={() => void refreshRegistry()}>{t('common.refresh')}</Button>
      </div>

      <PluginResultsBar allTags={allTags} selectedTags={selectedTags} onToggle={toggleTag} onClear={clearTags}
        label={t('ecpaPlugins.tagFilter')} allLabel={t('ecpaPlugins.tagAll')} pickerLabel={t('ecpaPlugins.tagPicker')}
        clearLabel={t('ecpaPlugins.tagPickerClear')} emptyLabel={t('ecpaPlugins.tagPickerEmpty')}
        hasActiveFilter={hasActiveFilter} clearFiltersLabel={t('ecpaPlugins.clearFilters')} onClearFilters={clearFilters}
        resultCountText={t('ecpaPlugins.resultCount', { count: filteredPlugins.length })} />

      {filteredPlugins.length > 0 ? (
        <div className="ecpa-plugin-grid">
          {filteredPlugins.map(plugin => {
            const repoUrl = safePluginWebURL(plugin.repository);
            const listedEntry = resolveEcpaStoreEntry(storeEntries, plugin.id);
            const entry = listedEntry ?? (storeLoaded && supported !== false && (registered !== null || Boolean(storeError)) && isInstallableEcpaEntry(plugin) ? synthesizeStoreEntry(plugin) : undefined);
            const isInstalling = installEntry?.id === plugin.id || installRetryId === plugin.id;
            const isSwitching = isInstalling && sourceSwitchId === plugin.id;
            const confirmedVer = confirmedInstalls.current.get(plugin.id);
            const isInstalled = entry?.installed === true || confirmedVer !== undefined;
            const installedVer = entry?.installed ? entry.installedVersion : confirmedVer;
            const hasUpdate = isInstalled && isStoreUpdateAvailable(installedVer, entry?.version);
            const actionBusy = installEntry !== null || Boolean(installRetryId);
            const unavailable = entry ? '' : !isInstallableEcpaEntry(plugin) ? t('ecpaPlugins.installUnavailable.noRepository')
              : supported === false ? t('ecpaPlugins.installUnavailable.unsupported')
              : registered === false ? t('ecpaPlugins.installUnavailable.sourceNotRegistered')
              : !storeLoaded || registered === null ? '' : (storeError || t('ecpaPlugins.installUnavailable.notFound'));
            const waiting = !entry && !unavailable && (!storeLoaded || registered === null) ? t('ecpaPlugins.loadingStore') : '';
            const storePending = Boolean(!entry && !unavailable && (waiting || !storeLoaded || registered === null));
            const labelKey = isSwitching ? 'ecpaPlugins.sourceSwitch' : isInstalling ? 'ecpaPlugins.installing' : hasUpdate ? 'ecpaPlugins.update' : 'ecpaPlugins.install';
            return (
              <PluginStoreCard key={plugin.id} id={plugin.id} name={plugin.name} logo={plugin.logo}
                extraClassName={unavailable ? 'is-unavailable' : undefined}
                versionNode={plugin.version ? (hasUpdate
                  ? <span className="ecpa-plugin-version" title={t('ecpaPlugins.updateTo', { version: entry?.version ?? plugin.version })}>{installedVer} → {entry?.version}</span>
                  : <span className="ecpa-plugin-version">{plugin.version}</span>) : null}
                description={getEcpaPluginDescription(plugin, locale)} author={plugin.author} license={plugin.license} tags={plugin.tags}
                extraBody={<>
                  {unavailable ? <p className="ecpa-plugin-unavailable"><TriangleAlert size={14} aria-hidden="true" /><span>{unavailable}</span></p> : null}
                  {installErrors[plugin.id] && <Notice tone="error" variant="text">{t('ecpaPlugins.installFailed', { error: installErrors[plugin.id] })}</Notice>}
                </>}
                copied={copiedId === plugin.id} copyLabel={t(copiedId === plugin.id ? 'ecpaPlugins.copied' : 'ecpaPlugins.copyId')}
                repoUrl={repoUrl} repoTitle={repoUrl || t('ecpaPlugins.openRepo')} openRepoLabel={t('ecpaPlugins.openRepo')}
                onCopy={() => void copyId(plugin.id)}
                onOpenRepo={() => { if (repoUrl) void openExternalUrl({ url: repoUrl }).catch(() => undefined); }}
                actionSlot={!entry && unavailable ? (
                  <button type="button" className="secondary-button compact-button ecpa-install-blocked" title={unavailable} disabled>{t('ecpaPlugins.install')}</button>
                ) : isInstalled ? (<>
                  <span className={`ecpa-plugin-installed-badge${hasUpdate ? ' has-update' : ''}`}>
                    {hasUpdate ? <Download size={13} aria-hidden="true" /> : <Check size={13} aria-hidden="true" />}
                    {t(hasUpdate ? 'ecpaPlugins.updateAvailable' : 'ecpaPlugins.installed')}
                  </span>
                  {hasUpdate ? <button type="button" className="primary-button compact-button" disabled={actionBusy || !entry} title={isSwitching ? t('ecpaPlugins.sourceSwitch') : !entry ? unavailable : undefined} onClick={() => { if (entry) openInstall(entry, !listedEntry, true); }}>{t(labelKey)}</button> : null}
                </>) : (
                  <button type="button" className="primary-button compact-button" disabled={actionBusy || !entry} title={isSwitching ? t('ecpaPlugins.sourceSwitch') : entry ? undefined : waiting || unavailable} aria-busy={storePending || undefined} onClick={() => { if (entry) openInstall(entry, !listedEntry, false); }}>
                    {storePending ? <RefreshCw size={14} className="spin" aria-hidden="true" /> : null}{t(storePending ? 'common.loading' : labelKey)}
                  </button>
                )}
              />
            );
          })}
        </div>
      ) : (
        <EmptyState className="ecpa-plugin-empty" icon={<Puzzle size={36} />} title={t('ecpaPlugins.emptyFiltered')}
          action={hasActiveFilter ? <button type="button" className="secondary-button" onClick={clearFilters}>{t('ecpaPlugins.clearFilters')}</button> : undefined} />
      )}
      {installEntry && <PluginInstallDialog key={installEntry.storeId} entry={installEntry}
        onClose={() => { installSynthesized.current = false; installAsUpdate.current = false; setInstallEntry(null); }}
        onInstalled={installed} onError={e => void handleInstallError(installEntry, e)} />}
      {confirmationDialog}
    </div>
  );
}
