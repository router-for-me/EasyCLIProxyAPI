import { Notice } from "../components/Notice";
import { EmptyState } from "../components/EmptyState";
import { Button, IconButton } from "../components/Button";
import { SearchInput } from "../components/SearchInput";
import { ResourceSkeleton } from "../components/Skeleton";
import { PageHeader } from "../components/PageHeader";
import { Tabs } from "../components/Tabs";
import { Switch } from "../components/Switch";
import { open, pickBrowserFile, uploadTempFile, useRuntimeCapabilities } from "../services/platform";
import { restartCoreProcess } from "../services/coreLifecycle";
import { openExternalUrl } from "../services/appSettings";
import { openCoreLogsDirectory } from "../services/coreSettings";
import {
  getPluginSupport,
  installLocalPlugin,
  pluginsApi,
  pluginStoreApi,
  type PluginListEntry,
  type PluginListResponse,
  type PluginStoreEntry,
  type PluginStoreResponse,
} from "../services/plugins";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { PluginLogo } from "../components/ProviderLogo";
import { Check, Copy, Download, ExternalLink, Folder, LogIn, Puzzle, RefreshCw, Settings2, Trash2 } from "lucide-react";
import { useI18n } from "../i18n";
import { pluginText } from "../i18n/plugins";
import { FloatingNotice, useAppNotice } from "../appNotice";
import { useConfirmation } from "../components/ConfirmationDialog";
import { buildPluginResourceRoute, collectPluginResourceEntries, getPluginTitle, isDefaultPluginStoreSource, getPluginRepositorySlug, notifyPluginResourcesChanged, type PluginResourceEntry } from "../services/pluginResources";
import { getPluginStatus, isPluginInstalled } from "../services/pluginStatus";
import { filterInstalledStorePlugins, refreshPluginReleaseVersions } from "../services/pluginReleaseVersions";
import { waitForPluginInstall, waitForPluginToggle, type PluginActionStatus } from "../services/pluginPolling";
import { getPluginStoreLocalizedDescription, type PluginStoreInstallResult } from "../services/plugins";
import { getPluginRepositorySlug as repositorySlug } from "../services/pluginResources";
import { PluginConfigDialog } from "./PluginConfigDialog";
import { PluginInstallDialog } from "./PluginInstallDialog";
import { PluginOAuthDialog } from "./PluginOAuthDialog";
import { GitHubTokenHint, isGitHubRateLimit } from "./PluginRateLimitHint";
import { PluginSettingsPanel } from "./PluginSettingsPanel";
import { EcpaPluginsPage, TagFilterRow } from "./EcpaPluginsPage";
import "./PluginsPage.css";

export type PluginPageTab = "installed" | "store" | "ecpa" | "settings";
type Tab = PluginPageTab;
const message = (error: unknown) => error instanceof Error ? error.message : String(error);

/** The same plugin can arrive from several hints; the first entry wins. */
function dedupeStoreEntries(entries: PluginStoreEntry[]): PluginStoreEntry[] {
  const seen = new Set<string>();
  return entries.filter(entry => !seen.has(entry.id) && Boolean(seen.add(entry.id)));
}

/** Keeps a startup update visible even before the store resolves that plugin. */
function knownUpdateEntry(store: PluginStoreResponse, id: string, version: string): PluginStoreEntry {
  const found = store.plugins.find(entry => entry.id === id);
  if (found) return { ...found, updateAvailable: true, version };
  return {
    storeId: id, sourceId: '', sourceName: '', sourceUrl: '', id, name: id, description: '',
    author: '', version, repository: '', installType: '', authRequired: false, authConfigured: false,
    platforms: [], logo: '', homepage: '', license: '', tags: [], locales: {},
    installed: true, installedVersion: '', installedSourceId: '', installSourceStatus: 'matched',
    path: '', configured: false, registered: false, enabled: false, effectiveEnabled: false,
    updateAvailable: true,
  };
}

export function PluginsPage({ discoveredPlugins = [], discoveredUpdates = {}, initialTab, onPluginUpdatesResolved }: {
  /** Plugins the sidebar already loaded, so startup updates show without a second check. */
  discoveredPlugins?: PluginListEntry[];
  /** Plugin ID → newer version found by the startup check. */
  discoveredUpdates?: Record<string, string>;
  initialTab?: PluginPageTab;
  onPluginUpdatesResolved?: (pluginIDs: string[]) => void;
} = {}) {
  const { t, locale } = useI18n();
  const pt = (key: Parameters<typeof pluginText>[0]) => pluginText(key, locale);
  const [tab, setTab] = useState<Tab>(initialTab ?? "installed");
  const [supported, setSupported] = useState<boolean | null>(null);
  const [data, setData] = useState<PluginListResponse | null>(null);
  const [store, setStore] = useState<PluginStoreResponse | null>(null);
  const [localUpdates, setLocalUpdates] = useState<PluginStoreResponse | null>(null);
  const [loading, setLoading] = useState(initialTab !== "ecpa");
  const [logoReloadKey, setLogoReloadKey] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [search, setSearch] = useState("");
  const searchRef = useRef<HTMLInputElement>(null);
  const [filter, setFilter] = useState("all");
  // Store tags are multi-select and share the featured page's one-line filter row.
  const [storeTags, setStoreTags] = useState<string[]>([]);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const copyStoreId = async (id: string) => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) await navigator.clipboard.writeText(id);
    } catch {
      // Clipboard writes can fail in non-secure or headless contexts.
    }
    setCopiedId(id);
    if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
    copyTimerRef.current = setTimeout(() => {
      setCopiedId(current => (current === id ? null : current));
      copyTimerRef.current = null;
    }, 1500);
  };
  useEffect(() => () => {
    if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
  }, []);
  const [configPlugin, setConfigPlugin] = useState<PluginListEntry | null>(null);
  const [installEntry, setInstallEntry] = useState<PluginStoreEntry | null>(null);
  const [oauthPlugin, setOAuthPlugin] = useState<PluginListEntry | null>(null);
  const [restartRequired, setRestartRequired] = useState(false);
  const requests = useRef(0);
  const mounted = useRef(false);
  const pending = useRef(false);
  const tabRef = useRef(tab);
  tabRef.current = tab;
  const notice = useAppNotice();
  // Startup check targets stay listed even when the store copy of the plugin is absent.
  const previousDiscovery = useRef<{ plugins: PluginListEntry[]; updates: Record<string, string> }>({
    plugins: [], updates: {},
  });
  const { askConfirmation, confirmationDialog } = useConfirmation();

  useEffect(() => { mounted.current = true; return () => { mounted.current = false; ++requests.current; }; }, []);
  const load = useCallback(async (target: Tab = tabRef.current, refreshVersions = false, notifyCheckResult = false) => {
    const revision = ++requests.current;
    setLoading(true); setError("");
    try {
      const support = await getPluginSupport();
      if (!mounted.current || revision !== requests.current) return;
      setSupported(support);
      if (!support) { setData(null); setStore(null); setLocalUpdates(null); return; }
      const next = await pluginsApi.list();
      if (!mounted.current || revision !== requests.current) return;
      setData(next);
      notifyPluginResourcesChanged();
      if (target === "store") {
        let nextStore = await pluginStoreApi.list();
        if (!mounted.current || revision !== requests.current) return;
        if (refreshVersions) {
          nextStore = await refreshPluginReleaseVersions(nextStore);
          if (!mounted.current || revision !== requests.current) return;
        }
        setStore(nextStore);
        if (notifyCheckResult) {
          const updatableCount = nextStore.plugins.filter(entry =>
            entry.installed && entry.updateAvailable && ["matched", "assumed"].includes(entry.installSourceStatus),
          ).length;
          if (updatableCount > 0) notice.showNotice(`${pt("updatesFound")} (${updatableCount})`, "info");
          else if (!nextStore.sourceErrors.length) notice.showNotice(pt("allUpToDate"), "success");
        }
      } else if (target === "installed" && refreshVersions) {
        const nextStore = await pluginStoreApi.list();
        if (!mounted.current || revision !== requests.current) return;
        const updates = await refreshPluginReleaseVersions(
          filterInstalledStorePlugins(nextStore, next.plugins.filter(isPluginInstalled)),
        );
        if (!mounted.current || revision !== requests.current) return;
        setLocalUpdates(updates);
        if (notifyCheckResult) {
          const updatableCount = updates.plugins.filter(entry => entry.updateAvailable).length;
          if (updatableCount > 0) notice.showNotice(`${pt("updatesFound")} (${updatableCount})`, "info");
          else if (!updates.sourceErrors.length) notice.showNotice(pt("allUpToDate"), "success");
        }
      }
    } catch (reason) { if (mounted.current && revision === requests.current) setError(message(reason)); }
    finally { if (mounted.current && revision === requests.current) setLoading(false); }
  }, [locale, notice]);
  useEffect(() => { if (tab !== "ecpa") void load(tab); }, [tab]);

  // Reuse the startup check's targets so the plugin page shows them immediately.
  useEffect(() => {
    if (pending.current || !supported) return;
    const previous = previousDiscovery.current;
    const changed = discoveredPlugins.length !== previous.plugins.length
      || discoveredPlugins.some((plugin, index) => plugin.id !== previous.plugins[index]?.id
        || plugin.metadata?.version !== previous.plugins[index]?.metadata?.version)
      || Object.values(discoveredUpdates).sort().join() !== Object.values(previous.updates).sort().join();
    previousDiscovery.current = { plugins: discoveredPlugins, updates: discoveredUpdates };
    if (!changed) return;
    let cancelled = false;
    void (async () => {
      try {
        const nextStore = await pluginStoreApi.list();
        if (cancelled || !mounted.current) return;
        const known = Object.entries(discoveredUpdates).map(([id, version]) =>
          knownUpdateEntry(nextStore, id, version));
        const plugins = dedupeStoreEntries([
          ...filterInstalledStorePlugins(nextStore, discoveredPlugins.filter(isPluginInstalled)).plugins,
          ...known,
        ]);
        if (!plugins.length) return;
        const updates = await refreshPluginReleaseVersions({ ...nextStore, plugins });
        if (!cancelled && mounted.current) setLocalUpdates(updates);
      } catch {
        // The startup check stays silent; the plugin page reports its own errors.
      }
    })();
    return () => { cancelled = true; };
  }, [discoveredPlugins, discoveredUpdates, supported]);

  // Follow existing files for a bounded period after config writes. Missing
  // binaries cannot load by waiting, and the API does not report loading progress.
  const pendingPlugins = data?.pluginsEnabled
    ? data.plugins.filter(plugin => plugin.path && plugin.enabled && !plugin.effectiveEnabled).map(plugin => plugin.id).sort().join("|")
    : "";
  useEffect(() => {
    if (!pendingPlugins || busy || loading || restartRequired || installEntry) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout>;
    let attempts = 0;
    const revision = requests.current;
    const poll = async () => {
      try {
        const next = await pluginsApi.list();
        if (cancelled || requests.current !== revision) return;
        setData(next);
        notifyPluginResourcesChanged();
      } catch { /* The manual refresh exposes errors without replacing action feedback. */ }
      if (!cancelled && ++attempts < 8) timer = setTimeout(() => void poll(), 1500);
    };
    timer = setTimeout(() => void poll(), 1500);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [pendingPlugins, busy, loading, restartRequired, installEntry]);

  const mutate = async (operation: () => Promise<unknown>, success: string) => {
    if (pending.current) return;
    pending.current = true; setBusy(true); setError("");
    ++requests.current;
    try {
      await operation();
      if (!mounted.current) return;
      notice.showNotice(success, "success");
      await load();
    } catch (reason) { if (mounted.current) setError(message(reason)); }
    finally { pending.current = false; if (mounted.current) setBusy(false); }
  };
  const reportStatus = (status: PluginActionStatus, success: string) => {
    if (!mounted.current || status === "cancelled") return;
    notice.showNotice(status === "ready" ? success : pt(status === "restart" ? "restart" : status === "globalDisabled" ? "disabledHint" : "runtimePending"), status === "ready" ? "success" : "info");
  };
  const toggle = async (plugin: PluginListEntry) => {
    if (pending.current) return;
    pending.current = true; setBusy(true); setError("");
    ++requests.current;
    let written = false;
    try {
      await pluginsApi.updateEnabled(plugin.id, !plugin.enabled);
      written = true;
      const status = await waitForPluginToggle(plugin.id, !plugin.enabled, () => !mounted.current);
      reportStatus(status, pt("runtimeReady"));
      if (mounted.current) await load();
    } catch (reason) {
      if (mounted.current) setError(`${written ? pt("refreshFailed") + " " : ""}${message(reason)}`);
    } finally { pending.current = false; if (mounted.current) setBusy(false); }
  };
  const checkSingleUpdate = async (plugin: PluginListEntry) => {
    if (pending.current) return;
    pending.current = true; setBusy(true); setError("");
    const revision = ++requests.current;
    try {
      const nextStore = await pluginStoreApi.list();
      if (!mounted.current || revision !== requests.current) return;
      const filtered = filterInstalledStorePlugins(nextStore, [plugin]);
      if (!filtered.plugins.length) {
        notice.showNotice(`${getPluginTitle(plugin)} · ${pt("notInStoreForUpdate")}`, "info");
        return;
      }
      const checked = await refreshPluginReleaseVersions(filtered);
      if (!mounted.current || revision !== requests.current) return;
      setLocalUpdates(previous => ({
        pluginsEnabled: checked.pluginsEnabled,
        pluginsDir: checked.pluginsDir,
        sourceErrors: checked.sourceErrors,
        plugins: [...(previous?.plugins.filter(entry => entry.id !== plugin.id) ?? []), ...checked.plugins],
      }));
      const entry = checked.plugins[0];
      if (entry?.updateAvailable) {
        const currentVer = entry.installedVersion || plugin.metadata?.version || "";
        notice.showNotice(`${getPluginTitle(plugin)}: ${currentVer ? `${currentVer} → ` : ""}${entry.version}`, "info");
      } else if (!checked.sourceErrors.length) {
        notice.showNotice(`${getPluginTitle(plugin)} · ${pt("upToDate")}`, "success");
      }
    } catch (reason) {
      if (mounted.current && revision === requests.current) setError(message(reason));
    } finally {
      pending.current = false;
      if (mounted.current) setBusy(false);
    }
  };
  const installed = async (result: PluginStoreInstallResult) => {
    ++requests.current;
    onPluginUpdatesResolved?.([result.id]);
    setRestartRequired(previous => previous || result.restartRequired);
    setLocalUpdates(previous => previous ? {
      ...previous,
      plugins: previous.plugins.map(entry => entry.id === result.id
        ? { ...entry, installed: true, installedVersion: result.version || entry.version, updateAvailable: false }
        : entry),
    } : null);
    try {
      reportStatus(await waitForPluginInstall(result, () => !mounted.current), pt("installedSuccess"));
    } catch (reason) {
      if (mounted.current) { setError(`${pt("refreshFailed")} ${message(reason)}`); notifyPluginResourcesChanged(); }
    } finally { setInstallEntry(null); }
    if (mounted.current) await load();
  };
  const updateAll = async () => {
    if (pending.current) return;
    let currentUpdates = localUpdates;
    if (!currentUpdates) {
      pending.current = true; setBusy(true); setError("");
      const revision = ++requests.current;
      try {
        const currentList = data ?? await pluginsApi.list();
        if (!mounted.current || revision !== requests.current) return;
        const nextStore = await pluginStoreApi.list();
        if (!mounted.current || revision !== requests.current) return;
        currentUpdates = await refreshPluginReleaseVersions(
          filterInstalledStorePlugins(nextStore, currentList.plugins.filter(isPluginInstalled)),
        );
        if (!mounted.current || revision !== requests.current) return;
        setLocalUpdates(currentUpdates);
      } catch (reason) {
        if (mounted.current && revision === requests.current) setError(message(reason));
        return;
      } finally {
        pending.current = false;
        if (mounted.current) setBusy(false);
      }
    }
    const installedIds = new Set((data?.plugins ?? []).filter(isPluginInstalled).map(plugin => plugin.id));
    const candidates = (currentUpdates?.plugins ?? []).filter(entry =>
      installedIds.has(entry.id) && entry.installed && entry.updateAvailable
      && ["matched", "assumed"].includes(entry.installSourceStatus)
      && (!entry.authRequired || entry.authConfigured),
    );
    if (!candidates.length) {
      if (!currentUpdates?.sourceErrors.length) notice.showNotice(pt("allUpToDate"), "success");
      return;
    }
    const summary = candidates.map(entry => {
      const currentVer = entry.installedVersion || data?.plugins.find(p => p.id === entry.id)?.metadata?.version || "";
      return `${entry.name || entry.id}: ${currentVer ? `${currentVer} → ` : ""}${entry.version}`;
    }).join("\n");
    const accepted = await askConfirmation({
      title: `${pt("updateAll")} (${candidates.length})`,
      message: `${summary}\n\n${pt("updateAllConfirm")}`,
      confirmText: pt("updateAll"),
    });
    if (!accepted || !mounted.current || pending.current) return;
    pending.current = true; setBusy(true); setError("");
    ++requests.current;
    let anyRestart = false;
    let finalStatus: PluginActionStatus = "ready";
    const completed = new Map<string, string>();
    try {
      for (const entry of candidates) {
        if (!mounted.current) break;
        const result = await pluginStoreApi.install(entry.id, { sourceId: entry.sourceId });
        completed.set(entry.id, result.version || entry.version);
        if (result.restartRequired) anyRestart = true;
        const status = await waitForPluginInstall(result, () => !mounted.current);
        if (status !== "ready") finalStatus = status;
      }
      if (mounted.current && anyRestart) setRestartRequired(true);
      if (mounted.current && completed.size > 0) {
        onPluginUpdatesResolved?.([...completed.keys()]);
        setLocalUpdates(previous => previous ? {
          ...previous,
          plugins: previous.plugins.map(entry => completed.has(entry.id)
            ? { ...entry, installed: true, installedVersion: completed.get(entry.id) || entry.version, updateAvailable: false }
            : entry),
        } : null);
      }
      if (mounted.current) {
        reportStatus(anyRestart ? "restart" : finalStatus, `${pt("updateAllSuccess")} (${completed.size})`);
        await load("installed");
      }
    } catch (reason) {
      if (mounted.current) {
        if (completed.size > 0) {
          setLocalUpdates(previous => previous ? {
            ...previous,
            plugins: previous.plugins.map(entry => completed.has(entry.id)
              ? { ...entry, installed: true, installedVersion: completed.get(entry.id) || entry.version, updateAvailable: false }
              : entry),
          } : null);
          await load("installed");
        }
        setError(message(reason));
      }
    } finally {
      pending.current = false;
      if (mounted.current) setBusy(false);
    }
  };
  const remove = async (plugin: PluginListEntry) => {
    const installed = isPluginInstalled(plugin);
    const label = pt(installed ? "remove" : "removeConfig");
    const accepted = await askConfirmation({ title: `${label} · ${getPluginTitle(plugin)}`, message: pt(installed ? "removeHint" : "removeConfigHint"), confirmText: label, variant: "danger" });
    if (!accepted || !mounted.current) return;
    await mutate(async () => {
      const result = await pluginsApi.deletePlugin(plugin.id);
      if (mounted.current && result.restartRequired) setRestartRequired(true);
      if (installed) onPluginUpdatesResolved?.([plugin.id]);
    }, pt(installed ? "removed" : "removedConfig"));
  };
  const capabilities = useRuntimeCapabilities();
  const installLocal = async () => {
    if (pending.current) return;
    pending.current = true; setBusy(true);
    try {
      let selected: string | null = null;
      let filename = "";
      if (capabilities.supportsNativeDialog) {
        selected = await open({ directory: false, title: pt("localInstall"), filters: [{ name: pt("localBinary"), extensions: ["dll", "so", "dylib"] }] });
        if (!selected || !mounted.current) return;
        filename = selected.split(/[\\/]/).pop() || selected;
        if (!await askConfirmation({ title: pt("localInstall"), message: `${filename}\n\n${pt("localTrust")}`, confirmText: pt("install") }) || !mounted.current) return;
      } else {
        const file = await pickBrowserFile(".so,.dll,.dylib");
        if (!file || !mounted.current) return;
        filename = file.name;
        if (!await askConfirmation({ title: pt("localInstall"), message: `${filename}\n\n${pt("localTrust")}`, confirmText: pt("install") }) || !mounted.current) return;
        const uploaded = await uploadTempFile(file);
        if (!mounted.current) return;
        selected = uploaded.path;
      }
      const path = await installLocalPlugin(selected);
      if (!mounted.current) return;
      setRestartRequired(true);
      setSearch(""); setFilter("all"); setTab("installed");
      notice.showNotice(`${pt("localInstalled")} ${path}`, "info");
      notifyPluginResourcesChanged();
      await load("installed");
    } catch (reason) { if (mounted.current) setError(message(reason)); }
    finally { pending.current = false; if (mounted.current) setBusy(false); }
  };
  const openResource = (entry: PluginResourceEntry) => window.dispatchEvent(new CustomEvent("app:navigate", { detail: buildPluginResourceRoute(entry.pluginID, entry.menuIndex) }));
  const matches = (values: (string | undefined)[]) => values.join(" ").toLowerCase().includes(search.trim().toLowerCase());
  const plugins = (data?.plugins ?? []).filter(plugin => matches([plugin.id, plugin.metadata?.name, plugin.metadata?.author]));
  const installedPlugins = (data?.plugins ?? []).filter(isPluginInstalled);
  const installedIDSet = new Set(installedPlugins.map(plugin => plugin.id));
  const updatablePlugins = (localUpdates?.plugins ?? []).filter(entry =>
    installedIDSet.has(entry.id) && entry.installed && entry.updateAvailable
    && ["matched", "assumed"].includes(entry.installSourceStatus)
    && (!entry.authRequired || entry.authConfigured),
  );
  // A tag that leaves the store must not keep filtering silently.
  const storeAllTags = useMemo(() => {
    const seen = new Set<string>();
    for (const entry of store?.plugins ?? []) for (const tag of entry.tags) if (tag) seen.add(tag);
    return Array.from(seen);
  }, [store]);
  useEffect(() => {
    setStoreTags(current => {
      const kept = current.filter(tag => storeAllTags.includes(tag));
      return kept.length === current.length ? current : kept;
    });
  }, [storeAllTags]);
  const storePlugins = (store?.plugins ?? []).filter(plugin => matches([plugin.id, plugin.name, plugin.description, getPluginStoreLocalizedDescription(plugin, locale), plugin.author, ...plugin.tags])
    && (filter === "all" || (filter === "installed" && plugin.installed) || (filter === "updates" && plugin.updateAvailable))
    && (storeTags.length === 0 || storeTags.some(tag => plugin.tags.includes(tag))));
  const sourceErrors = (tab === "installed" ? localUpdates : store)?.sourceErrors ?? [];
  const locked = busy || loading || Boolean(configPlugin || installEntry || oauthPlugin);

  return <div className="plugins-page" role="region" aria-label={pt("title")}>
    <div className="plugin-navigation">
      {(supported !== null || tab === "ecpa") && (
        <PageHeader
          className="plugin-topbar"
          title={pt("title")}
          tabs={
            <Tabs className="plugin-tabs secondary-page-tabs" aria-label={pt("title")} value={tab} disabled={busy}
              onChange={value => { setTab(value); setSearch(""); setFilter("all"); setStoreTags([]); }}
              items={(["installed", "store", "ecpa", "settings"] as const).map(value => ({ value, id: `plugin-tab-${value}`, panelId: "plugin-tab-panel", label: pt(value === "installed" ? "local" : value === "ecpa" ? "featured" : value) }))} />
          }
        />
      )}
      <div className="ecpa-plugins-controls plugin-toolbar">
        {supported === true && tab !== "settings" && tab !== "ecpa" && <>
        <SearchInput
          ref={searchRef}
          containerClassName="plugin-search ecpa-plugin-search"
          clearButtonClassName="plugin-search-clear"
          clearLabel={t("common.clear")}
          value={search}
          onChange={setSearch}
          placeholder={tab === "store" ? t("ecpaPlugins.search") : pt("search")}
          aria-label={pt("search")}
        />
        </>}
        <div className="plugin-toolbar-actions">
        {supported === true && tab === "installed" && <div className="plugin-toolbar-group">
          <Button variant="secondary" className="plugin-check-updates" disabled={locked || !installedPlugins.length} icon={<RefreshCw size={16} aria-hidden="true" />} onClick={() => void load("installed", true, true)}>{pt("checkUpdates")}</Button>
          <Button variant={updatablePlugins.length > 0 ? "primary" : "secondary"} className="plugin-update-all" disabled={locked || !installedPlugins.length || (localUpdates !== null && updatablePlugins.length === 0)} icon={<Download size={16} aria-hidden="true" />} onClick={() => void updateAll()}>{updatablePlugins.length > 0 ? `${pt("updateAll")} (${updatablePlugins.length})` : pt("updateAll")}</Button>
        </div>}
        {tab !== "ecpa" && <div className="plugin-toolbar-group">
        <Button variant="secondary" className="plugin-development-guide" icon={<ExternalLink size={16} aria-hidden="true" />} onClick={() => void openExternalUrl({ url: "https://help.router-for.me/cn/plugin/development.html" }).catch(reason => { if (mounted.current) setError(message(reason)); })}>{pt("developmentGuide")}</Button>
        {data && !data.pluginsEnabled ? <span className="plugin-disabled-hint" role="status" aria-label={pt("disabledHint")} title={pt("disabledHint")}>{pt("pluginsOff")}</span> : null}
        <Button variant="secondary" className="plugin-refresh" disabled={locked} icon={<RefreshCw size={16} aria-hidden="true" />} onClick={() => { setLogoReloadKey(value => value + 1); void load(tabRef.current, tabRef.current === "installed"); }}>{t("common.refresh")}</Button>
        </div>}
        </div>
      </div>
    </div>
    <div className="plugin-tab-panel" id="plugin-tab-panel" role={(supported !== null || tab === "ecpa") ? "tabpanel" : undefined} aria-labelledby={(supported !== null || tab === "ecpa") ? `plugin-tab-${tab}` : undefined}>
    {tab !== "ecpa" && error && <Notice tone="error" icon={false} className="plugin-banner" action={<button className="secondary-button" disabled={busy || loading} onClick={() => void load(tabRef.current, tabRef.current === "installed")}>{pt("retry")}</button>}>{error}{isGitHubRateLimit(error) ? <GitHubTokenHint /> : null}</Notice>}
    {tab === "ecpa" ? <EcpaPluginsPage /> : supported === false ? <EmptyState className="plugin-empty" icon={<Puzzle size={36} />}>{pt("unsupported")}</EmptyState> : supported === null ? <EmptyState className="plugin-empty" role="status">{loading ? t("common.loading") : pt("retry")}</EmptyState> : <>
      {restartRequired && <Notice tone="info" icon={false} className="plugin-banner" action={<button className="secondary-button" disabled={locked} onClick={async () => { if (await askConfirmation({ title: pt("restartButton"), message: pt("restartConfirm") })) void mutate(async () => { await restartCoreProcess(); if (mounted.current) setRestartRequired(false); }, pt("saved")); }}>{pt("restartButton")}</button>}>{pt("restart")}</Notice>}
      <>
        {tab !== "settings" && !loading && storeAllTags.length > 0 ? <div className="ecpa-results-bar plugin-store-results-bar">
          <TagFilterRow
            allTags={storeAllTags}
            selectedTags={storeTags}
            onToggle={tag => setStoreTags(current => current.includes(tag) ? current.filter(value => value !== tag) : [...current, tag])}
            onClear={() => setStoreTags([])}
            label={pt("tagFilter")}
            allLabel={pt("tagAll")}
            pickerLabel={pt("moreTags")}
            clearLabel={pt("clearTags")}
            emptyLabel={pt("noTags")}
          />
          <div className="ecpa-results-meta">
            {(search || storeTags.length > 0) ? <button type="button" className="link-button muted ecpa-clear-filters" onClick={() => { setSearch(""); setStoreTags([]); }}>{pt("clearFilters")}</button> : null}
            <span className="ecpa-results-count">{pt("resultCount").replace("{count}", String(tab === "store" ? storePlugins.length : plugins.length))}</span>
          </div>
        </div> : null}
        {tab === "settings" ? <PluginSettingsPanel onSaved={() => { notice.showNotice(pt("saved")); void load(); }} globalControl={<label className="plugin-global-toggle"><Switch checked={data?.pluginsEnabled ?? false} disabled={locked || !data} onChange={e => { const enabled = e.target.checked; void mutate(() => pluginsApi.updateSettings({ enabled }), pt("saved")); }} />{pt("global")}</label>} /> : <>
          {sourceErrors.length ? <details className="plugin-source-errors surface-frame"><summary>{pt("sourceErrors")}</summary>{sourceErrors.map((entry, index) => <p key={index}>{entry.sourceName || entry.sourceId || entry.sourceUrl}: {entry.message}</p>)}{sourceErrors.some(entry => isGitHubRateLimit(entry.message)) ? <GitHubTokenHint /> : null}</details> : null}
          {loading && (tab === "installed" ? !plugins.length : !storePlugins.length)
            ? <ResourceSkeleton variant="cards" rows={3} label={t("common.loading")} />
            : loading && <p className="plugin-loading" role="status">{t("common.loading")}…</p>}
          {tab === "installed" ? <div className="plugin-grid">{plugins.map(plugin => {
            const status = getPluginStatus(plugin, data?.pluginsEnabled ?? false);
            const installed = isPluginInstalled(plugin);
            const storeEntry = localUpdates?.plugins.find(entry => entry.id === plugin.id);
            const fallbackLogo = storeEntry?.logo || store?.plugins.find(entry => entry.id === plugin.id)?.logo;
            const update = storeEntry?.updateAvailable ? storeEntry : undefined;
            const currentVersion = plugin.metadata?.version || storeEntry?.installedVersion;
            const versionText = update
              ? `${update.installedVersion || currentVersion} → ${update.version}`
              : [currentVersion, storeEntry?.version && !storeEntry.updateAvailable ? pt("upToDate") : undefined].filter(Boolean).join(" · ");
            const meta = [versionText, plugin.metadata?.author || storeEntry?.author].filter(Boolean).join(" · ");
            const removeLabel = `${pt(installed ? "remove" : "removeConfig")} ${getPluginTitle(plugin)}`;
            return <article className="surface-card plugin-card plugin-local-card" key={plugin.id}>
            <div className="plugin-card-title"><span className="plugin-icon"><PluginLogo src={plugin.logo || plugin.metadata?.logo || fallbackLogo} size={23} className="plugin-logo" reloadKey={logoReloadKey} /></span><div><h2>{getPluginTitle(plugin)}</h2>{getPluginTitle(plugin) !== plugin.id && <code title={plugin.id}>{plugin.id}</code>}</div><span className={`plugin-badge ${status === "active" ? "active" : status === "missingFile" || status === "notLoaded" ? "warning" : ""}`}>{pt(status)}</span></div>
            {!plugin.path && <p className="plugin-card-description">{pt("missingFileHint")}</p>}
            {status === "notLoaded" && <p className="plugin-card-description">{pt("notLoadedHint")}</p>}
            {meta && <p className="plugin-meta" title={meta}>{meta}</p>}
            {plugin.path && <p className="plugin-path" title={plugin.path}>{plugin.path}</p>}
            {collectPluginResourceEntries([plugin]).length > 0 && <div className="plugin-menus">{collectPluginResourceEntries([plugin]).map(entry => <button key={entry.menuIndex} title={entry.description} className="secondary-button small-button" disabled={locked} onClick={() => openResource(entry)}><ExternalLink size={14} />{entry.label}</button>)}</div>}
            <div className="plugin-card-actions">
              {installed && (update
                ? <button className="primary-button compact-button" disabled={locked || (update.authRequired && !update.authConfigured)} onClick={() => setInstallEntry(update)}><Download size={15} />{pt(update.authRequired && !update.authConfigured ? "authMissing" : "update")}</button>
                : <button className="secondary-button compact-button" disabled={locked} onClick={() => void checkSingleUpdate(plugin)}><RefreshCw size={15} />{pt("checkUpdate")}</button>)}
              {plugin.effectiveEnabled && plugin.supportsOAuth && plugin.oauthProvider && <button className="secondary-button compact-button" disabled={locked} onClick={() => setOAuthPlugin(plugin)}><LogIn size={15} />{pt("oauth")}</button>}
              {installed ? <button className="secondary-button compact-button" disabled={locked} onClick={() => void toggle(plugin)}>{pt(plugin.enabled ? "disabled" : "enabled")}</button> : <button className="secondary-button compact-button" disabled={locked} onClick={() => { setSearch(plugin.id); setFilter("all"); setTab("store"); }}><Download size={15} />{pt("findInStore")}</button>}
              <button className="secondary-button compact-button" disabled={locked} onClick={() => setConfigPlugin(plugin)}><Settings2 size={15} />{pt("configure")}</button>
              {status === "notLoaded" && capabilities.canOpenFileManager && <button className="secondary-button compact-button" disabled={locked} onClick={() => void openCoreLogsDirectory().catch(reason => { if (mounted.current) setError(message(reason)); })}><Folder size={15} />{pt("openLogs")}</button>}
              <IconButton variant="danger" quiet={false} className="plugin-delete" disabled={locked} aria-label={removeLabel} title={removeLabel} onClick={() => void remove(plugin)}><Trash2 size={16} /></IconButton>
            </div>
          </article>; })}</div> : <>
            <div className="plugin-grid">{storePlugins.map(entry => {
              const repository = repositorySlug(entry.repository);
              const official = isDefaultPluginStoreSource(entry);
              const updating = entry.installed && entry.updateAvailable;
              return <article className="surface-card ecpa-plugin-card" key={entry.storeId} tabIndex={0}>
                <div className="ecpa-plugin-card-title">
                  <span className="ecpa-plugin-icon"><PluginLogo src={entry.logo} size={23} className="plugin-logo" reloadKey={logoReloadKey} /></span>
                  <div>
                    <h2>{entry.name || entry.id}</h2>
                    <code title={entry.id}>{entry.id}</code>
                  </div>
                  {entry.version ? <span className="ecpa-plugin-version">{entry.installedVersion && updating ? `${entry.installedVersion} → ${entry.version}` : entry.version}</span> : null}
                </div>
                <p className="ecpa-plugin-description">{getPluginStoreLocalizedDescription(entry, locale)}</p>
                <p className="ecpa-plugin-meta">
                  {entry.author ? <span>{t("ecpaPlugins.author", { author: entry.author })}</span> : null}
                  {entry.license ? <span>{t("ecpaPlugins.license", { license: entry.license })}</span> : null}
                </p>
                {entry.tags.length > 0 && <div className="ecpa-plugin-card-tags">{entry.tags.map(tag => <span key={tag} className="ecpa-plugin-card-tag">{tag}</span>)}</div>}
                <div className="ecpa-plugin-card-actions">
                  <button type="button" className="secondary-button compact-button" onClick={() => void copyStoreId(entry.id)}>
                    {copiedId === entry.id ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}
                    {pt(copiedId === entry.id ? "copied" : "copyId")}
                  </button>
                  <button type="button" className="secondary-button compact-button ecpa-repo-button"
                    disabled={!repository}
                    title={entry.repository || pt("repository")}
                    onClick={() => void openExternalUrl({ url: `https://github.com/${repository}` }).catch(reason => { if (mounted.current) setError(message(reason)); })}>
                    <ExternalLink size={15} aria-hidden="true" />
                    {pt("openRepo")}
                  </button>
                  <span className="ecpa-plugin-action-slot">
                    {entry.installed && !updating ? (
                      <span className="ecpa-plugin-installed-badge">
                        <Check size={13} aria-hidden="true" />
                        {pt("installed")}
                      </span>
                    ) : (
                      <button type="button" className="primary-button compact-button"
                        disabled={locked || (entry.authRequired && !entry.authConfigured)}
                        title={entry.authRequired && !entry.authConfigured ? pt("authMissing") : entry.repository}
                        onClick={() => setInstallEntry(entry)}>
                        {pt(entry.authRequired && !entry.authConfigured ? "authMissing" : updating ? "update" : entry.installed ? "reinstall" : "install")}
                      </button>
                    )}
                  </span>
                </div>
              </article>;
            })}</div>
          </>}
          {!loading && !error && (tab === "installed" ? !plugins.length : !storePlugins.length) && <EmptyState className="plugin-empty" icon={<Puzzle size={36} />} title={pt(search || filter !== "all" || storeTags.length > 0 ? "noMatches" : "empty")} action={tab === "installed" && !search ? <button className="primary-button" onClick={() => setTab("store")}>{pt("store")}</button> : undefined}>{tab === "installed" && !search ? pt("emptyHint") : null}</EmptyState>}
        </>}
      </>
    </>}
    </div>
    {configPlugin && <PluginConfigDialog plugin={configPlugin} onClose={() => setConfigPlugin(null)} onSaved={() => { notice.showNotice(pt("saved")); void load(); }} />}
    {installEntry && <PluginInstallDialog key={installEntry.storeId} entry={installEntry} onClose={() => setInstallEntry(null)} onInstalled={installed} />}
    {oauthPlugin && <PluginOAuthDialog plugin={oauthPlugin} onClose={() => setOAuthPlugin(null)} onCompleted={() => { notice.showNotice(pt("authorized")); void load(); }} />}
    {confirmationDialog}<FloatingNotice notice={notice.notice} onDismiss={notice.clearNotice} />
  </div>;
}
