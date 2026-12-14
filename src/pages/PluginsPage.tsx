import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, Download, ExternalLink, Folder, LogIn, Puzzle, RefreshCw, Settings2, Trash2 } from "lucide-react";
import { FloatingNotice, useAppNotice } from "../appNotice";
import { Button, IconButton } from "../components/Button";
import { useConfirmation } from "../components/ConfirmationDialog";
import { EmptyState } from "../components/EmptyState";
import { Notice } from "../components/Notice";
import { PageHeader } from "../components/PageHeader";
import { PluginLogo } from "../components/ProviderLogo";
import { SearchInput } from "../components/SearchInput";
import { ResourceSkeleton } from "../components/Skeleton";
import { Switch } from "../components/Switch";
import { Tabs } from "../components/Tabs";
import { useI18n } from "../i18n";
import { pluginText } from "../i18n/plugins";
import { openExternalUrl } from "../services/appSettings";
import { restartCoreProcess } from "../services/coreLifecycle";
import { openCoreLogsDirectory } from "../services/coreSettings";
import { loadOAuthBrowserPreference } from "../services/oauth";
import { useRuntimeCapabilities } from "../services/platform";
import { waitForPluginInstall, waitForPluginToggle, type PluginActionStatus } from "../services/pluginPolling";
import { filterInstalledStorePlugins, refreshPluginReleaseVersions } from "../services/pluginReleaseVersions";
import { buildPluginResourceRoute, collectPluginResourceEntries, getPluginRepositorySlug, getPluginTitle, notifyPluginResourcesChanged, type PluginResourceEntry } from "../services/pluginResources";
import { pluginStoreTabEntries } from "../services/pluginStoreDedupe";
import { getPluginStatus, isPluginInstalled } from "../services/pluginStatus";
import {
  getPluginStoreLocalizedDescription, getPluginSupport, pluginsApi, pluginStoreApi,
  type PluginListEntry, type PluginListResponse, type PluginStoreEntry, type PluginStoreInstallResult, type PluginStoreResponse,
} from "../services/plugins";
import { EcpaPluginsPage, PluginResultsBar } from "./EcpaPluginsPage";
import { PluginConfigDialog } from "./PluginConfigDialog";
import { PluginInstallDialog } from "./PluginInstallDialog";
import { PluginOAuthDialog } from "./PluginOAuthDialog";
import { GitHubTokenHint, isGitHubRateLimit } from "./PluginRateLimitHint";
import { PluginSettingsPanel } from "./PluginSettingsPanel";
import { errorMessage, PluginRestartNotice, PluginStoreCard, useCopiedId, useTagSelection } from "./PluginShared";
import "./PluginsPage.css";

export type PluginPageTab = "installed" | "store" | "ecpa" | "settings";
const isUpdatable = (e: PluginStoreEntry) =>
  e.installed && e.updateAvailable && (e.installSourceStatus === "matched" || e.installSourceStatus === "assumed");
const selectUpdatable = (updates: PluginStoreResponse | null, installed: PluginListEntry[]) => {
  const ids = new Set(installed.map(p => p.id));
  return (updates?.plugins ?? []).filter(e => ids.has(e.id) && isUpdatable(e) && (!e.authRequired || e.authConfigured));
};
const dedupeById = (entries: PluginStoreEntry[]) => {
  const seen = new Set<string>();
  return entries.filter(e => !seen.has(e.id) && Boolean(seen.add(e.id)));
};
const knownUpdateEntry = (store: PluginStoreResponse, id: string, version: string): PluginStoreEntry => {
  const found = store.plugins.find(e => e.id === id);
  return found ? { ...found, updateAvailable: true, version } : {
    storeId: id, sourceId: "", sourceName: "", sourceUrl: "", id, name: id, description: "", author: "", version,
    repository: "", installType: "", authRequired: false, authConfigured: false, platforms: [], logo: "", homepage: "",
    license: "", tags: [], locales: {}, installed: true, installedVersion: "", installedSourceId: "", installSourceStatus: "matched",
    path: "", configured: false, registered: false, enabled: false, effectiveEnabled: false, updateAvailable: true,
  };
};
const applyCompleted = (prev: PluginStoreResponse | null, updates: Map<string, string>): PluginStoreResponse | null =>
  prev ? { ...prev, plugins: prev.plugins.map(e => updates.has(e.id) ? { ...e, installed: true, installedVersion: updates.get(e.id) || e.version, updateAvailable: false } : e) } : null;

export function PluginsPage({ discoveredPlugins = [], discoveredUpdates = {}, initialTab, onPluginUpdatesResolved }: {
  discoveredPlugins?: PluginListEntry[]; discoveredUpdates?: Record<string, string>;
  initialTab?: PluginPageTab; onPluginUpdatesResolved?: (pluginIDs: string[]) => void;
} = {}) {
  const { t, locale } = useI18n();
  const pt = (key: Parameters<typeof pluginText>[0]) => pluginText(key, locale);
  const [tab, setTab] = useState<PluginPageTab>(initialTab ?? "installed");
  const [supported, setSupported] = useState<boolean | null>(null);
  const [data, setData] = useState<PluginListResponse | null>(null);
  const [store, setStore] = useState<PluginStoreResponse | null>(null);
  const [localUpdates, setLocalUpdates] = useState<PluginStoreResponse | null>(null);
  const [loading, setLoading] = useState(initialTab !== "ecpa");
  const [logoReloadKey, setLogoReloadKey] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState("all");
  const [configPlugin, setConfigPlugin] = useState<PluginListEntry | null>(null);
  const [installEntry, setInstallEntry] = useState<PluginStoreEntry | null>(null);
  const [oauthPlugin, setOAuthPlugin] = useState<PluginListEntry | null>(null);
  const [restartRequired, setRestartRequired] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);
  const requests = useRef(0), mounted = useRef(false), pending = useRef(false), tabRef = useRef(tab);
  tabRef.current = tab;
  const prevDiscovery = useRef<{ plugins: PluginListEntry[]; updates: Record<string, string> }>({ plugins: [], updates: {} });
  const { copiedId, copyId } = useCopiedId();
  const notice = useAppNotice();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const capabilities = useRuntimeCapabilities();

  useEffect(() => { mounted.current = true; return () => { mounted.current = false; ++requests.current; }; }, []);
  const notifyCheckSummary = useCallback((count: number, hasErrors: boolean) => {
    if (count > 0) notice.showNotice(`${pluginText("updatesFound", locale)} (${count})`, "info");
    else if (!hasErrors) notice.showNotice(pluginText("allUpToDate", locale), "success");
  }, [locale, notice]);

  const load = useCallback(async (target: PluginPageTab = tabRef.current, refreshVersions = false, notifyResult = false, forceList = false) => {
    const rev = ++requests.current;
    const active = () => mounted.current && rev === requests.current;
    setLoading(true); setError("");
    try {
      const support = await getPluginSupport();
      if (!active()) return;
      setSupported(support);
      if (!support) { setData(null); setStore(null); setLocalUpdates(null); return; }
      const next = await pluginsApi.list(forceList ? { force: true } : undefined);
      if (!active()) return;
      setData(next);
      notifyPluginResourcesChanged();
      if (target === "store" || (target === "installed" && refreshVersions)) {
        const listed = await pluginStoreApi.list();
        if (!active()) return;
        const base = target === "installed" ? filterInstalledStorePlugins(listed, next.plugins.filter(isPluginInstalled)) : listed;
        const resolved = refreshVersions ? await refreshPluginReleaseVersions(base) : base;
        if (!active()) return;
        if (target === "store") setStore(resolved); else setLocalUpdates(resolved);
        if (notifyResult) {
          const count = resolved.plugins.filter(e => (target === "store" ? isUpdatable(e) : e.updateAvailable)).length;
          notifyCheckSummary(count, resolved.sourceErrors.length > 0);
        }
      }
    } catch (r) { if (active()) setError(errorMessage(r)); }
    finally { if (active()) setLoading(false); }
  }, [notifyCheckSummary]);

  useEffect(() => { if (tab !== "ecpa") void load(tab); }, [tab]);

  useEffect(() => {
    if (pending.current || !supported) return;
    const prev = prevDiscovery.current;
    const changed = discoveredPlugins.length !== prev.plugins.length
      || discoveredPlugins.some((p, i) => p.id !== prev.plugins[i]?.id || p.metadata?.version !== prev.plugins[i]?.metadata?.version)
      || Object.values(discoveredUpdates).sort().join() !== Object.values(prev.updates).sort().join();
    prevDiscovery.current = { plugins: discoveredPlugins, updates: discoveredUpdates };
    if (!changed) return;
    let cancelled = false;
    void (async () => {
      try {
        const nextStore = await pluginStoreApi.list();
        if (cancelled || !mounted.current) return;
        const list = dedupeById([
          ...filterInstalledStorePlugins(nextStore, discoveredPlugins.filter(isPluginInstalled)).plugins,
          ...Object.entries(discoveredUpdates).map(([id, version]) => knownUpdateEntry(nextStore, id, version)),
        ]);
        if (!list.length) return;
        const updates = await refreshPluginReleaseVersions({ ...nextStore, plugins: list });
        if (!cancelled && mounted.current) setLocalUpdates(updates);
      } catch { /* silent startup check */ }
    })();
    return () => { cancelled = true; };
  }, [discoveredPlugins, discoveredUpdates, supported]);

  const pendingPlugins = data?.pluginsEnabled ? data.plugins.filter(p => p.path && p.enabled && !p.effectiveEnabled).map(p => p.id).sort().join("|") : "";
  useEffect(() => {
    if (!pendingPlugins || busy || loading || restartRequired || installEntry) return;
    let cancelled = false, attempts = 0, timer: ReturnType<typeof setTimeout>;
    const rev = requests.current;
    const poll = async () => {
      try {
        const next = await pluginsApi.list({ force: true });
        if (cancelled || requests.current !== rev) return;
        setData(next); notifyPluginResourcesChanged();
      } catch { /* manual refresh surfaces errors */ }
      if (!cancelled && ++attempts < 8) timer = setTimeout(() => void poll(), 1500);
    };
    timer = setTimeout(() => void poll(), 1500);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [pendingPlugins, busy, loading, restartRequired, installEntry]);

  const runBusy = async (task: (rev: number) => Promise<void>) => {
    if (pending.current) return;
    pending.current = true; setBusy(true); setError("");
    const rev = ++requests.current;
    try { await task(rev); }
    catch (r) { if (mounted.current && rev === requests.current) setError(errorMessage(r)); }
    finally { pending.current = false; if (mounted.current) setBusy(false); }
  };
  const mutate = (op: () => Promise<unknown>, success: string) => runBusy(async () => {
    await op(); if (!mounted.current) return; notice.showNotice(success, "success"); await load();
  });
  const reportStatus = (st: PluginActionStatus, ok: string) => {
    if (mounted.current && st !== "cancelled") {
      notice.showNotice(st === "ready" ? ok : pt(st === "restart" ? "restart" : st === "globalDisabled" ? "disabledHint" : "runtimePending"), st === "ready" ? "success" : "info");
    }
  };
  const toggle = (plugin: PluginListEntry) => runBusy(async () => {
    let written = false;
    try {
      await pluginsApi.updateEnabled(plugin.id, !plugin.enabled); written = true;
      reportStatus(await waitForPluginToggle(plugin.id, !plugin.enabled, () => !mounted.current), pt("runtimeReady"));
      if (mounted.current) await load();
    } catch (r) { throw new Error(`${written ? `${pt("refreshFailed")} ` : ""}${errorMessage(r)}`); }
  });
  const checkSingleUpdate = (plugin: PluginListEntry) => runBusy(async (rev) => {
    const filtered = filterInstalledStorePlugins(await pluginStoreApi.list(), [plugin]);
    if (!mounted.current || rev !== requests.current) return;
    if (!filtered.plugins.length) { notice.showNotice(`${getPluginTitle(plugin)} · ${pt("notInStoreForUpdate")}`, "info"); return; }
    const checked = await refreshPluginReleaseVersions(filtered);
    if (!mounted.current || rev !== requests.current) return;
    setLocalUpdates(prev => ({ ...checked, plugins: [...(prev?.plugins.filter(e => e.id !== plugin.id) ?? []), ...checked.plugins] }));
    const entry = checked.plugins[0];
    if (entry?.updateAvailable) notice.showNotice(`${getPluginTitle(plugin)}: ${entry.installedVersion || plugin.metadata?.version ? `${entry.installedVersion || plugin.metadata?.version} → ` : ""}${entry.version}`, "info");
    else if (!checked.sourceErrors.length) notice.showNotice(`${getPluginTitle(plugin)} · ${pt("upToDate")}`, "success");
  });
  const installed = async (result: PluginStoreInstallResult) => {
    ++requests.current; onPluginUpdatesResolved?.([result.id]);
    setRestartRequired(p => p || result.restartRequired);
    setLocalUpdates(p => applyCompleted(p, new Map([[result.id, result.version]])));
    try { reportStatus(await waitForPluginInstall(result, () => !mounted.current), pt("installedSuccess")); }
    catch (r) { if (mounted.current) { setError(`${pt("refreshFailed")} ${errorMessage(r)}`); notifyPluginResourcesChanged(); } }
    finally { setInstallEntry(null); }
    if (mounted.current) await load();
  };
  const installedPlugins = (data?.plugins ?? []).filter(isPluginInstalled);
  const updatablePlugins = selectUpdatable(localUpdates, installedPlugins);

  const updateAll = async () => {
    if (pending.current) return;
    let currentUpdates = localUpdates;
    if (!currentUpdates) {
      let fetched: PluginStoreResponse | null = null;
      await runBusy(async (rev) => {
        const list = data ?? await pluginsApi.list();
        if (!mounted.current || rev !== requests.current) return;
        const nextStore = await pluginStoreApi.list();
        if (!mounted.current || rev !== requests.current) return;
        fetched = await refreshPluginReleaseVersions(filterInstalledStorePlugins(nextStore, list.plugins.filter(isPluginInstalled)));
        if (mounted.current && rev === requests.current) setLocalUpdates(fetched);
      });
      if (!fetched) return;
      currentUpdates = fetched;
    }
    const candidates = selectUpdatable(currentUpdates, installedPlugins);
    if (!candidates.length) { if (!currentUpdates?.sourceErrors.length) notice.showNotice(pt("allUpToDate"), "success"); return; }
    const summary = candidates.map(e => {
      const cur = e.installedVersion || data?.plugins.find(p => p.id === e.id)?.metadata?.version || "";
      return `${e.name || e.id}: ${cur ? `${cur} → ` : ""}${e.version}`;
    }).join("\n");
    if (!await askConfirmation({ title: `${pt("updateAll")} (${candidates.length})`, message: `${summary}\n\n${pt("updateAllConfirm")}`, confirmText: pt("updateAll") }) || !mounted.current || pending.current) return;
    await runBusy(async () => {
      let anyRestart = false; let finalStatus: PluginActionStatus = "ready";
      const completed = new Map<string, string>();
      try {
        for (const entry of candidates) {
          if (!mounted.current) break;
          const res = await pluginStoreApi.install(entry.id, { sourceId: entry.sourceId });
          completed.set(entry.id, res.version || entry.version);
          if (res.restartRequired) anyRestart = true;
          const st = await waitForPluginInstall(res, () => !mounted.current);
          if (st !== "ready") finalStatus = st;
        }
        if (mounted.current && anyRestart) setRestartRequired(true);
        if (mounted.current && completed.size) { onPluginUpdatesResolved?.([...completed.keys()]); setLocalUpdates(p => applyCompleted(p, completed)); }
        if (mounted.current) { reportStatus(anyRestart ? "restart" : finalStatus, `${pt("updateAllSuccess")} (${completed.size})`); await load("installed"); }
      } catch (r) {
        if (mounted.current && completed.size) {
          setLocalUpdates(p => applyCompleted(p, completed));
          await load("installed");
          if (mounted.current) setError(errorMessage(r));
          return;
        }
        throw r;
      }
    });
  };
  const remove = async (plugin: PluginListEntry) => {
    const isInst = isPluginInstalled(plugin), label = pt(isInst ? "remove" : "removeConfig");
    if (!await askConfirmation({ title: `${label} · ${getPluginTitle(plugin)}`, message: pt(isInst ? "removeHint" : "removeConfigHint"), confirmText: label, variant: "danger" }) || !mounted.current) return;
    await mutate(async () => {
      const res = await pluginsApi.deletePlugin(plugin.id);
      if (mounted.current && res.restartRequired) setRestartRequired(true);
      if (isInst) onPluginUpdatesResolved?.([plugin.id]);
    }, pt(isInst ? "removed" : "removedConfig"));
  };

  const openResource = (e: PluginResourceEntry) => window.dispatchEvent(new CustomEvent("app:navigate", { detail: buildPluginResourceRoute(e.pluginID, e.menuIndex) }));
  const matches = (vals: (string | undefined)[]) => vals.join(" ").toLowerCase().includes(search.trim().toLowerCase());
  const plugins = (data?.plugins ?? []).filter(p => matches([p.id, p.metadata?.name, p.metadata?.author]));
  const storeTabEntries = useMemo(() => pluginStoreTabEntries(store?.plugins ?? []), [store]);
  const storeAllTags = useMemo(() => Array.from(new Set(storeTabEntries.flatMap(e => e.tags).filter(Boolean))), [storeTabEntries]);
  const { selectedTags: storeTags, toggleTag: toggleStoreTag, clearTags: clearStoreTags } = useTagSelection(storeAllTags);
  const storePlugins = storeTabEntries.filter(p =>
    matches([p.id, p.name, p.description, getPluginStoreLocalizedDescription(p, locale), p.author, ...p.tags])
    && (filter === "all" || (filter === "installed" && p.installed) || (filter === "updates" && p.updateAvailable))
    && (!storeTags.length || storeTags.some(tag => p.tags.includes(tag))));
  const sourceErrors = (tab === "installed" ? localUpdates : store)?.sourceErrors ?? [];
  const locked = busy || loading || Boolean(configPlugin || installEntry || oauthPlugin);

  return (
    <div className="plugins-page" role="region" aria-label={pt("title")}>
      <div className="plugin-navigation">
        {(supported !== null || tab === "ecpa") && (
          <PageHeader className="plugin-topbar" title={pt("title")} tabs={
            <Tabs className="plugin-tabs secondary-page-tabs" aria-label={pt("title")} value={tab} disabled={busy}
              onChange={v => { setTab(v); setSearch(""); setFilter("all"); clearStoreTags(); }}
              items={(["installed", "store", "ecpa", "settings"] as const).map(v => ({ value: v, id: `plugin-tab-${v}`, panelId: "plugin-tab-panel", label: pt(v === "installed" ? "local" : v === "ecpa" ? "featured" : v) }))} />
          } />
        )}
        <div className="ecpa-plugins-controls plugin-toolbar">
          {supported === true && tab !== "settings" && tab !== "ecpa" && (
            <SearchInput ref={searchRef} containerClassName="plugin-search ecpa-plugin-search" clearButtonClassName="plugin-search-clear"
              clearLabel={t("common.clear")} value={search} onChange={setSearch}
              placeholder={tab === "store" ? t("ecpaPlugins.search") : pt("search")} aria-label={pt("search")} />
          )}
          <div className="plugin-toolbar-actions">
            {supported === true && tab === "installed" && <div className="plugin-toolbar-group">
              <Button variant="secondary" className="plugin-check-updates" disabled={locked || !installedPlugins.length} icon={<RefreshCw size={16} aria-hidden="true" />} onClick={() => void load("installed", true, true, true)}>{pt("checkUpdates")}</Button>
              <Button variant={updatablePlugins.length > 0 ? "primary" : "secondary"} className="plugin-update-all" disabled={locked || !installedPlugins.length || (localUpdates !== null && !updatablePlugins.length)} icon={<Download size={16} aria-hidden="true" />} onClick={() => void updateAll()}>
                {updatablePlugins.length > 0 ? `${pt("updateAll")} (${updatablePlugins.length})` : pt("updateAll")}
              </Button>
            </div>}
            {tab !== "ecpa" && <div className="plugin-toolbar-group">
              <Button variant="secondary" className="plugin-development-guide" icon={<ExternalLink size={16} aria-hidden="true" />} onClick={() => void openExternalUrl({ url: "https://help.router-for.me/cn/plugin/development.html" }).catch(r => { if (mounted.current) setError(errorMessage(r)); })}>{pt("developmentGuide")}</Button>
              {data && !data.pluginsEnabled ? <span className="plugin-disabled-hint" aria-label={pt("disabledHint")} title={pt("disabledHint")}>{pt("pluginsOff")}</span> : null}
              <Button variant="secondary" className="plugin-refresh" disabled={locked} icon={<RefreshCw size={16} aria-hidden="true" />} onClick={() => { setLogoReloadKey(v => v + 1); void load(tabRef.current, tabRef.current === "installed", false, true); }}>{t("common.refresh")}</Button>
            </div>}
          </div>
        </div>
      </div>

      <div className="plugin-tab-panel" id="plugin-tab-panel" role={(supported !== null || tab === "ecpa") ? "tabpanel" : undefined} aria-labelledby={(supported !== null || tab === "ecpa") ? `plugin-tab-${tab}` : undefined}>
        {tab !== "ecpa" && error && <Notice tone="error" icon={false} className="plugin-banner" action={<button className="secondary-button" disabled={busy || loading} onClick={() => void load(tabRef.current, tabRef.current === "installed", false, true)}>{pt("retry")}</button>}>{error}{isGitHubRateLimit(error) ? <GitHubTokenHint /> : null}</Notice>}
        {tab === "ecpa" ? <EcpaPluginsPage /> : supported === false ? <EmptyState className="plugin-empty" icon={<Puzzle size={36} />}>{pt("unsupported")}</EmptyState> : supported === null ? <EmptyState className="plugin-empty" role="status">{loading ? t("common.loading") : pt("retry")}</EmptyState> : <>
          {restartRequired && <PluginRestartNotice message={pt("restart")} buttonLabel={pt("restartButton")} disabled={locked} onRestart={async () => {
            if (await askConfirmation({ title: pt("restartButton"), message: pt("restartConfirm") })) void mutate(async () => { await restartCoreProcess(); if (mounted.current) setRestartRequired(false); }, pt("saved"));
          }} />}
          {tab === "store" && !loading && storeAllTags.length > 0 ? (
            <PluginResultsBar className="plugin-store-results-bar" allTags={storeAllTags} selectedTags={storeTags} onToggle={toggleStoreTag} onClear={clearStoreTags}
              label={pt("tagFilter")} allLabel={pt("tagAll")} pickerLabel={pt("moreTags")} clearLabel={pt("clearTags")} emptyLabel={pt("noTags")}
              hasActiveFilter={Boolean(search || storeTags.length)} clearFiltersLabel={pt("clearFilters")} onClearFilters={() => { setSearch(""); clearStoreTags(); }}
              resultCountText={pt("resultCount").replace("{count}", String(tab === "store" ? storePlugins.length : plugins.length))} />
          ) : null}
          {tab === "settings" ? (
            <PluginSettingsPanel onSaved={() => { notice.showNotice(pt("saved")); void load(); }} globalControl={
              <label className="plugin-global-toggle"><Switch checked={data?.pluginsEnabled ?? false} disabled={locked || !data} onChange={e => { const enabled = e.target.checked; void mutate(() => pluginsApi.updateSettings({ enabled }), pt("saved")); }} />{pt("global")}</label>
            } />
          ) : <>
            {sourceErrors.length ? <details className="plugin-source-errors surface-frame"><summary>{pt("sourceErrors")}</summary>{sourceErrors.map((e, i) => <p key={i}>{e.sourceName || e.sourceId || e.sourceUrl}: {e.message}</p>)}{sourceErrors.some(e => isGitHubRateLimit(e.message)) ? <GitHubTokenHint /> : null}</details> : null}
            {loading && (tab === "installed" ? !plugins.length : !storePlugins.length)
              ? <ResourceSkeleton variant="cards" rows={3} label={t("common.loading")} />
              : loading && <p className="plugin-loading" role="status">{t("common.loading")}…</p>}
            {tab === "installed" ? <div className="plugin-grid">{plugins.map(plugin => {
              const status = getPluginStatus(plugin, data?.pluginsEnabled ?? false);
              const isInst = isPluginInstalled(plugin);
              const storeEntry = localUpdates?.plugins.find(e => e.id === plugin.id);
              const fallbackLogo = storeEntry?.logo || store?.plugins.find(e => e.id === plugin.id)?.logo;
              const update = storeEntry?.updateAvailable ? storeEntry : undefined;
              const curVer = plugin.metadata?.version || storeEntry?.installedVersion;
              const verText = update ? `${update.installedVersion || curVer} → ${update.version}` : [curVer, storeEntry?.version && !storeEntry.updateAvailable ? pt("upToDate") : undefined].filter(Boolean).join(" · ");
              const meta = [verText, plugin.metadata?.author || storeEntry?.author].filter(Boolean).join(" · ");
              const resources = collectPluginResourceEntries([plugin]);
              const removeLabel = `${pt(isInst ? "remove" : "removeConfig")} ${getPluginTitle(plugin)}`;
              return (
                <article className="surface-card plugin-card plugin-local-card" key={plugin.id}>
                  <div className="plugin-card-title">
                    <span className="plugin-icon"><PluginLogo src={plugin.logo || plugin.metadata?.logo || fallbackLogo} size={23} className="plugin-logo" reloadKey={logoReloadKey} /></span>
                    <div><h2>{getPluginTitle(plugin)}</h2>{getPluginTitle(plugin) !== plugin.id && <code title={plugin.id}>{plugin.id}</code>}</div>
                    <span className={`plugin-badge ${status === "active" ? "active" : status === "missingFile" || status === "notLoaded" ? "warning" : ""}`}>{pt(status)}</span>
                  </div>
                  {!plugin.path && <p className="plugin-card-description">{pt("missingFileHint")}</p>}
                  {status === "notLoaded" && <p className="plugin-card-description">{pt("notLoadedHint")}</p>}
                  {meta && <p className="plugin-meta" title={meta}>{meta}</p>}
                  {plugin.path && <p className="plugin-path" title={plugin.path}>{plugin.path}</p>}
                  {resources.length > 0 && <div className="plugin-menus">{resources.map(e => <button key={e.menuIndex} title={e.description} className="secondary-button small-button" disabled={locked} onClick={() => openResource(e)}><ExternalLink size={14} />{e.label}</button>)}</div>}
                  <div className="plugin-card-actions">
                    {isInst && (update
                      ? <button className="primary-button compact-button" disabled={locked || (update.authRequired && !update.authConfigured)} onClick={() => setInstallEntry(update)}><Download size={15} />{pt(update.authRequired && !update.authConfigured ? "authMissing" : "update")}</button>
                      : <button className="secondary-button compact-button" disabled={locked} onClick={() => void checkSingleUpdate(plugin)}><RefreshCw size={15} />{pt("checkUpdate")}</button>)}
                    {plugin.effectiveEnabled && plugin.supportsOAuth && plugin.oauthProvider && <button className="secondary-button compact-button" disabled={locked} onClick={() => setOAuthPlugin(plugin)}><LogIn size={15} />{pt("oauth")}</button>}
                    {isInst ? <button className="secondary-button compact-button" disabled={locked} onClick={() => void toggle(plugin)}>{pt(plugin.enabled ? "disabled" : "enabled")}</button> : <button className="secondary-button compact-button" disabled={locked} onClick={() => { setSearch(plugin.id); setFilter("all"); setTab("store"); }}><Download size={15} />{pt("findInStore")}</button>}
                    <button className="secondary-button compact-button" disabled={locked} onClick={() => setConfigPlugin(plugin)}><Settings2 size={15} />{pt("configure")}</button>
                    {status === "notLoaded" && capabilities.canOpenFileManager && <button className="secondary-button compact-button" disabled={locked} onClick={() => void openCoreLogsDirectory().catch(r => { if (mounted.current) setError(errorMessage(r)); })}><Folder size={15} />{pt("openLogs")}</button>}
                    <IconButton variant="danger" quiet={false} className="plugin-delete" disabled={locked} aria-label={removeLabel} title={removeLabel} onClick={() => void remove(plugin)}><Trash2 size={16} /></IconButton>
                  </div>
                </article>
              );
            })}</div> : <div className="plugin-grid">{storePlugins.map(entry => {
              const repo = getPluginRepositorySlug(entry.repository), updating = entry.installed && entry.updateAvailable;
              return (
                <PluginStoreCard key={entry.storeId} id={entry.id} name={entry.name} logo={entry.logo} reloadKey={logoReloadKey}
                  versionNode={entry.version ? <span className="ecpa-plugin-version">{entry.installedVersion && updating ? `${entry.installedVersion} → ${entry.version}` : entry.version}</span> : null}
                  description={getPluginStoreLocalizedDescription(entry, locale)} author={entry.author} license={entry.license} tags={entry.tags}
                  copied={copiedId === entry.id} copyLabel={pt(copiedId === entry.id ? "copied" : "copyId")}
                  repoUrl={repo} repoTitle={entry.repository || pt("repository")} openRepoLabel={pt("openRepo")}
                  onCopy={() => void copyId(entry.id)}
                  onOpenRepo={() => void openExternalUrl({ url: `https://github.com/${repo}` }).catch(r => { if (mounted.current) setError(errorMessage(r)); })}
                  actionSlot={entry.installed && !updating
                    ? <span className="ecpa-plugin-installed-badge"><Check size={13} aria-hidden="true" />{pt("installed")}</span>
                    : <button type="button" className="primary-button compact-button" disabled={locked || (entry.authRequired && !entry.authConfigured)} title={entry.authRequired && !entry.authConfigured ? pt("authMissing") : entry.repository} onClick={() => setInstallEntry(entry)}>{pt(entry.authRequired && !entry.authConfigured ? "authMissing" : updating ? "update" : entry.installed ? "reinstall" : "install")}</button>}
                />
              );
            })}</div>}
            {!loading && !error && (tab === "installed" ? !plugins.length : !storePlugins.length) && (
              <EmptyState className="plugin-empty" icon={<Puzzle size={36} />} title={pt(search || filter !== "all" || storeTags.length > 0 ? "noMatches" : "empty")}
                action={tab === "installed" && !search ? <button className="primary-button" onClick={() => setTab("store")}>{pt("store")}</button> : undefined}>
                {tab === "installed" && !search ? pt("emptyHint") : null}
              </EmptyState>
            )}
          </>}
        </>}
      </div>
      {configPlugin && <PluginConfigDialog plugin={configPlugin} onClose={() => setConfigPlugin(null)} onSaved={() => { notice.showNotice(pt("saved")); void load(); }} />}
      {installEntry && <PluginInstallDialog key={installEntry.storeId} entry={installEntry} onClose={() => setInstallEntry(null)} onInstalled={installed} />}
      {oauthPlugin && <PluginOAuthDialog plugin={oauthPlugin} browser={loadOAuthBrowserPreference() || 'default'} onClose={() => setOAuthPlugin(null)} onCompleted={() => { notice.showNotice(pt("authorized")); void load(); }} />}
      {confirmationDialog}<FloatingNotice notice={notice.notice} onDismiss={notice.clearNotice} />
    </div>
  );
}
