import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react';
import { Activity, Database, Gauge, Pencil, Plus, RefreshCw, Search, Trash2, TriangleAlert, Wallet, Wrench, X } from 'lucide-react';
import { FloatingNotice, MessageNotice, useAppNotice } from '../appNotice';
import { Checkbox } from '../components/Checkbox';
import { useConfirmation } from '../components/ConfirmationDialog';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { PageHeader } from '../components/PageHeader';
import { RoutingPanel } from '../components/routing/RoutingPanel';
import { Select } from '../components/Select';
import { SelectMenu } from '../components/SelectMenu';
import { Tabs } from '../components/Tabs';
import { getCurrentLocale, useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { usePrivacyMask } from '../privacy';
import { onUsageRecordsUpdated } from '../services/events';
import { formatCachedDate, formatCachedNumber } from '../services/intlCache';
import { createRefreshScheduler } from '../services/refreshScheduler';
import { selectedRemoteEndpoint } from '../services/remoteCpa';
import {
  applyUsageModelPrices, deleteUsageModelPrice, getUsageAnalysis, getUsageCollectorStatus, getUsageEvents,
  getUsageOverview, getUsagePricing, getUsageStorageSettings, previewUsageModelPrices, repairUsageCacheRecords,
  saveUsageModelPrice, saveUsageStorageSettings, shrinkUsageDatabase,
  type CollectorStatus, type ModelPrice, type ModelPriceSyncPreview, type TimelinePoint, type UsageOverview,
  type UsagePricing, type UsageQuery, type UsageRepairResult, type UsageStorageSettings,
} from '../services/usage';
import { calculateTokenComposition, getSpeedMode } from '../services/usageMetrics';
import { formatDuration, formatUsageNumber } from '../services/usageNumber';
import { usagePreferences } from '../services/usagePreferences';
import {
  buildUsageRangeQuery, loadUsageCustomEnd, loadUsageCustomStart, loadUsageRange,
  saveUsageCustomEnd, saveUsageCustomStart, saveUsageRange, type UsageRange,
} from '../services/usageRange';
import {
  buildUsageTrendSeries, clampTrendRatio, formatTrendAxisLabel, formatTrendRangeLabel, isClientPointInsideRect,
  niceCeiling, OTHER_TREND_MODEL_KEY, stackModelTokens, trendAxisTicks, trendPointIndexAtRatio, trendTimeAxisTicks, trendTimePosition,
} from '../services/usageTrend';
import { usageViewScopeKey } from '../services/usageViewScope';
import { pollWhileActive, windowActivity } from '../services/windowActivity';
import { UsageAnalysisView, type UsageAnalysis, type UsageCategory } from './UsageAnalysisView';
import { EventsView, type UsageEventPage } from './UsageEventsView';

type UsageTab = 'overview' | 'live-routing' | 'analysis' | 'events' | 'pricing' | 'data-management';
type SyncPriceDraft = { selected: boolean; price: ModelPrice; prompt: string; completion: string; cacheRead: string; cacheCreation: string };
type PriceDraft = { model: string; prompt: string; completion: string; cacheRead: string; cacheCreation: string };

const USAGE_TABS = [
  { value: 'overview', labelKey: 'usage.tab.overview' },
  { value: 'live-routing', labelKey: 'routing.live' },
  { value: 'analysis', labelKey: 'usage.tab.analysis' },
  { value: 'events', labelKey: 'usage.tab.events' },
  { value: 'pricing', labelKey: 'usage.tab.pricing' },
  { value: 'data-management', labelKey: 'usage.tab.dataManagement' },
] as const;

const TAB_KEY = 'cpa-gui.usage-records-tab.v1';
const PAGE_SIZE_KEY = 'cpa-gui.usage-events-page-size.v1';
const EVENT_PAGE_SIZES = [20, 50, 100, 200] as const;
const VALID_TABS = new Set<string>(['live-routing', 'analysis', 'events', 'pricing', 'data-management']);
const emptyAnalysis: UsageAnalysis = { models: [], providers: [], sources: [], apiKeys: [] };

const loadPageSize = (): number => {
  try {
    const saved = Number(usagePreferences.getItem(PAGE_SIZE_KEY));
    return EVENT_PAGE_SIZES.includes(saved as (typeof EVENT_PAGE_SIZES)[number]) ? saved : 50;
  } catch { return 50; }
};
const loadTab = (): UsageTab => {
  try {
    const saved = usagePreferences.getItem(TAB_KEY);
    return saved && VALID_TABS.has(saved) ? saved as UsageTab : 'overview';
  } catch { return 'overview'; }
};

const compactNumber = (v: number) => formatUsageNumber(v, getCurrentLocale());
const compactDuration = (v: number) => formatDuration(v, getCurrentLocale());
const INT_OPTS: Intl.NumberFormatOptions = {};
const FULL_DT_OPTS: Intl.DateTimeFormatOptions = {};
const USD_OPTS: Record<number, Intl.NumberFormatOptions> = {
  2: { minimumFractionDigits: 2, maximumFractionDigits: 2 },
  3: { minimumFractionDigits: 2, maximumFractionDigits: 3 },
  4: { minimumFractionDigits: 2, maximumFractionDigits: 4 },
  6: { minimumFractionDigits: 2, maximumFractionDigits: 6 },
  8: { minimumFractionDigits: 2, maximumFractionDigits: 8 },
};

const formatStorageBytes = (value: number) => {
  const bytes = Number.isFinite(value) ? Math.max(0, value) : 0;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
};

const formatUsd = (amount: number) => {
  if (!Number.isFinite(amount) || amount <= 0) return '$0.00';
  const digits = amount >= 100 ? 2 : amount >= 1 ? 3 : amount >= 0.01 ? 4 : amount >= 0.0001 ? 6 : 8;
  return `$${formatCachedNumber(getCurrentLocale(), amount, USD_OPTS[digits])}`;
};

const filterOptions = (items: UsageCategory[]) => items.filter((item) => item.key && item.label);

export function UsageRecordsPage() {
  const { t } = useI18n();
  const privacy = usePrivacyMask();
  const [activeTab, setActiveTab] = useState<UsageTab>(loadTab);
  const [range, setRange] = useState<UsageRange>(loadUsageRange);
  const [customStart, setCustomStart] = useState(loadUsageCustomStart);
  const [customEnd, setCustomEnd] = useState(loadUsageCustomEnd);
  const [model, setModel] = useState('');
  const [source, setSource] = useState('');
  const [apiKeyHash, setApiKeyHash] = useState('');
  const [result, setResult] = useState('all');
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(loadPageSize);
  const [status, setStatus] = useState<CollectorStatus | null>(null);
  const [overview, setOverview] = useState<UsageOverview | null>(null);
  const [overviewRange, setOverviewRange] = useState<Pick<UsageQuery, 'start' | 'end'>>({});
  const [analysis, setAnalysis] = useState<UsageAnalysis>(emptyAnalysis);
  const [optionsAnalysis, setOptionsAnalysis] = useState<UsageAnalysis>(emptyAnalysis);
  const [events, setEvents] = useState<UsageEventPage | null>(null);
  const [pricing, setPricing] = useState<UsagePricing | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const loadedFilterScopeKeyRef = useRef('');
  const optionsLoadedAtRef = useRef(0);
  const requestIdRef = useRef(0);
  const schedulerRef = useRef<ReturnType<typeof createRefreshScheduler> | null>(null);
  if (!schedulerRef.current) schedulerRef.current = createRefreshScheduler(1_000);

  useEffect(() => { try { usagePreferences.setItem(TAB_KEY, activeTab); } catch {} }, [activeTab]);
  useEffect(() => { try { usagePreferences.setItem(PAGE_SIZE_KEY, String(pageSize)); } catch {} }, [pageSize]);

  const buildQueries = useCallback(() => {
    const timeQuery = buildUsageRangeQuery({ range, customStart, customEnd });
    return {
      timeQuery,
      query: {
        ...timeQuery,
        model: model || undefined,
        upstream: source || undefined,
        api_key_hash: apiKeyHash || undefined,
        failed: result === 'failed' ? true : result === 'success' ? false : undefined,
        canceled: result === 'canceled' ? true : result === 'failed' ? false : undefined,
      } satisfies UsageQuery,
    };
  }, [apiKeyHash, customEnd, customStart, model, range, result, source]);

  const filterScopeKey = useMemo(() => usageViewScopeKey({
    tab: 'overview', range, customStart, customEnd, model: '', provider: '', source: '', apiKeyHash: '', result: 'all', page: 1, pageSize: 1,
  }), [customEnd, customStart, range]);

  const executeLoadData = useCallback(async (quiet = false) => {
    const requestId = ++requestIdRef.current;
    const { timeQuery, query } = buildQueries();
    if (!quiet) setLoading(true);
    try {
      const statusReq = getUsageCollectorStatus();
      const filtersChanged = loadedFilterScopeKeyRef.current !== filterScopeKey;
      const refreshOptions = filtersChanged || !quiet || Date.now() - optionsLoadedAtRef.current >= 30_000;
      const optionsReq = refreshOptions ? getUsageAnalysis({ query: timeQuery }) : Promise.resolve(null);
      const speedMode = getSpeedMode();
      if (activeTab === 'overview' || activeTab === 'live-routing') {
        const [nextStatus, nextOptions, nextOverview] = await Promise.all([statusReq, optionsReq, getUsageOverview({ query, speedMode })]);
        if (requestId !== requestIdRef.current) return;
        setStatus(nextStatus); if (nextOptions) setOptionsAnalysis(nextOptions); setOverview(nextOverview); setOverviewRange(timeQuery);
      } else if (activeTab === 'analysis') {
        const [nextStatus, nextOptions, nextOverview, nextAnalysis] = await Promise.all([
          statusReq, optionsReq, getUsageOverview({ query, speedMode }),
          model || source || apiKeyHash || result !== 'all' || !refreshOptions ? getUsageAnalysis({ query }) : optionsReq.then((a) => a ?? emptyAnalysis),
        ]);
        if (requestId !== requestIdRef.current) return;
        setStatus(nextStatus); if (nextOptions) setOptionsAnalysis(nextOptions); setOverview(nextOverview); setOverviewRange(timeQuery); setAnalysis(nextAnalysis);
      } else if (activeTab === 'events') {
        const [nextStatus, nextOptions, nextEvents] = await Promise.all([statusReq, optionsReq, getUsageEvents({ query: { ...query, page, page_size: pageSize } })]);
        if (requestId !== requestIdRef.current) return;
        setStatus(nextStatus); if (nextOptions) setOptionsAnalysis(nextOptions); setEvents(nextEvents);
      } else if (activeTab === 'pricing') {
        const [nextStatus, nextOptions, nextPricing] = await Promise.all([statusReq, optionsReq, getUsagePricing({ query })]);
        if (requestId !== requestIdRef.current) return;
        setStatus(nextStatus); if (nextOptions) setOptionsAnalysis(nextOptions); setPricing(nextPricing);
      } else {
        const [nextStatus, nextOptions] = await Promise.all([statusReq, optionsReq]);
        if (requestId !== requestIdRef.current) return;
        setStatus(nextStatus); if (nextOptions) setOptionsAnalysis(nextOptions);
      }
      if (filtersChanged) loadedFilterScopeKeyRef.current = filterScopeKey;
      if (refreshOptions) optionsLoadedAtRef.current = Date.now();
      setError('');
    } catch (e) { if (requestId === requestIdRef.current) setError(String(e)); }
    finally { if (requestId === requestIdRef.current) setLoading(false); }
  }, [activeTab, buildQueries, filterScopeKey, page, pageSize, model, source, apiKeyHash, result]);

  const loadData = useCallback((quiet = false, immediate = !quiet) => {
    if (!quiet) { setLoading(true); return schedulerRef.current!.runForeground(() => executeLoadData(false)); }
    return schedulerRef.current!.schedule(() => executeLoadData(quiet), immediate);
  }, [executeLoadData]);

  useEffect(() => () => { ++requestIdRef.current; schedulerRef.current?.cancelPending(); }, [loadData]);

  useEffect(() => {
    let disposed = false;
    let initial = true;
    let unlisten: (() => void) | null = null;
    const refresh = () => {
      if (!disposed && windowActivity.active()) {
        void loadData(!initial, false);
        initial = false;
      }
    };
    onUsageRecordsUpdated(refresh).then((stop) => { if (disposed) stop(); else unlisten = stop; }).catch(() => {});
    const stopPolling = pollWhileActive(refresh, 10_000, () => schedulerRef.current?.cancelPending());
    return () => { disposed = true; unlisten?.(); stopPolling(); };
  }, [loadData]);

  const changeFilter = (setter: (value: string) => void, value: string) => { setter(value); setPage(1); };
  const collectorTone = status?.state === 'error' ? 'error' : status?.state === 'collecting' ? 'success' : '';
  const showInitialLoading = activeTab !== 'data-management' && !error && loading
    && ((activeTab === 'overview' && !overview) || (activeTab === 'analysis' && !overview && !analysis) || (activeTab === 'events' && !events) || (activeTab === 'pricing' && !pricing));

  const modelOptions = filterOptions(optionsAnalysis.models);
  const sourceOptions = [...(optionsAnalysis.upstreams ?? [])].sort((a, b) => a.label.localeCompare(b.label));
  const keyOptions = filterOptions(optionsAnalysis.apiKeys);
  const currentQuery = buildQueries().query;

  const filterMenus = [
    {
      value: range, ariaLabel: t('usage.filter.timeRange'),
      onChange: (v: string) => { const r = v as UsageRange; setRange(r); saveUsageRange(r); setPage(1); },
      options: (['4h', '24h', 'today', '7d', '30d', 'all', 'custom'] as const).map((r) => ({ value: r, label: t(`usage.range.${r}`) })),
    },
    { value: model, ariaLabel: t('usage.filter.model'), onChange: (v: string) => changeFilter(setModel, v), options: [{ value: '', label: t('usage.filter.allModels') }, ...modelOptions.map((i) => ({ value: i.key, label: i.label }))] },
    { value: source, ariaLabel: t('usage.filter.source'), onChange: (v: string) => changeFilter(setSource, v), options: [{ value: '', label: t('usage.filter.allSources') }, ...sourceOptions.map((i) => ({ value: i.key, label: privacy.text(i.label) }))] },
    { value: apiKeyHash, ariaLabel: t('usage.column.key'), onChange: (v: string) => changeFilter(setApiKeyHash, v), options: [{ value: '', label: t('usage.filter.allKeys') }, ...keyOptions.map((i) => ({ value: i.key, label: i.label }))] },
    {
      value: result, ariaLabel: t('usage.filter.result'), onChange: (v: string) => changeFilter(setResult, v),
      options: [
        { value: 'all', label: t('usage.filter.allResults') },
        { value: 'success', label: t('usage.result.success') },
        { value: 'failed', label: t('usage.result.failed') },
        { value: 'canceled', label: t('usage.result.canceled') },
      ],
    },
  ];

  const filterPanel = (
    <section className="panel surface-bare usage-filter-panel">
      <div className="usage-filter-row">
        <div className="usage-filter-group">
          {filterMenus.map((menu) => (
            <div className="usage-filter-item" key={menu.ariaLabel}><SelectMenu value={menu.value} ariaLabel={menu.ariaLabel} onChange={menu.onChange} options={menu.options} /></div>
          ))}
        </div>
      </div>
      {range === 'custom' ? (
        <div className="usage-custom-range">
          <input type="datetime-local" value={customStart} onChange={(e) => { setCustomStart(e.currentTarget.value); saveUsageCustomStart(e.currentTarget.value); setPage(1); }} aria-label={t('usage.filter.startTime')} />
          <span>{t('usage.filter.to')}</span>
          <input type="datetime-local" value={customEnd} onChange={(e) => { setCustomEnd(e.currentTarget.value); saveUsageCustomEnd(e.currentTarget.value); setPage(1); }} aria-label={t('usage.filter.endTime')} />
        </div>
      ) : null}
    </section>
  );

  return (
    <section className="page management-page usage-records-page" data-active-tab={activeTab}>
      {error ? <MessageNotice message={error} onDismiss={() => setError('')} /> : null}
      <PageHeader
        className="usage-topbar" navClassName="usage-page-navigation" actionsClassName="usage-topbar-actions" title={t('usage.title')} hideTitleVisually
        tabs={<Tabs className="usage-tabs secondary-page-tabs" aria-label={t('usage.pageLabel')} value={activeTab} onChange={setActiveTab}
          items={USAGE_TABS.map(({ value, labelKey }) => ({ value, id: `usage-tab-${value}`, panelId: 'usage-tab-panel', label: <span>{t(labelKey)}</span> }))} />}
        actions={(
          <>
            <button type="button" className="link-button muted" title={t('ui.ux.usageScopeProxy')} onClick={() => window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'agent-usage' }))}>{t('ui.ux.usageSwitchToAgent')}</button>
            <div className={`usage-collector-state ${collectorTone}`} title={status?.message}>
              <span className="status-dot" />
              <strong>{status?.state === 'collecting' ? t('usage.collector.collecting') : status?.state === 'disabled' ? t('remote.usageDisabled') : status?.state === 'error' ? t('usage.collector.error') : t('usage.collector.waiting')}</strong>
              <span>{t('usage.longTermRecords', { count: compactNumber(status?.totalRecords ?? 0) })}</span>
            </div>
            <button type="button" className="icon-button quiet usage-refresh-btn" onClick={() => void loadData(false)} disabled={loading} title={t('usage.refresh')} aria-label={t('usage.refresh')}>
              <RefreshCw size={15} className={loading ? 'spin' : ''} />
            </button>
          </>
        )}
      />

      <div className="usage-tab-panel" id="usage-tab-panel" role="tabpanel" aria-labelledby={`usage-tab-${activeTab}`}>
        {status?.state === 'disabled' && !selectedRemoteEndpoint() ? (
          <Notice tone="warn" variant="box" action={
            <button type="button" className="secondary-button compact-button" onClick={() => {
              try { window.sessionStorage.setItem('cpa-gui.config-initial-subpage', 'diagnostics'); } catch {}
              window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'config' }));
            }}>{t('ui.ux.usageGoToSettings')}</button>
          }><span>{t('ui.ux.usageDisabledBanner')}</span></Notice>
        ) : null}
        {activeTab !== 'data-management' && activeTab !== 'live-routing' ? filterPanel : null}
        {showInitialLoading && activeTab !== 'events' ? <EmptyState className="usage-initial-loading" icon={<Database size={22} />}>{t('usage.loading')}</EmptyState> : null}
        {activeTab === 'live-routing' ? <RoutingPanel /> : null}
        {activeTab === 'overview' && overview ? <OverviewView overview={overview} range={overviewRange} /> : null}
        {activeTab === 'analysis' && (analysis || overview) ? <UsageAnalysisView analysis={analysis} overview={overview} range={overviewRange} /> : null}
        {activeTab === 'events' ? (
          <EventsView events={events ?? { items: [], total: 0, page, pageSize, totalPages: 1 }} loading={!events} pageSize={pageSize} query={currentQuery}
            onPage={setPage} onPageSizeChange={(size) => { setPageSize(size); setPage(1); }} />
        ) : null}
        {activeTab === 'pricing' && pricing ? <PricingView pricing={pricing} query={currentQuery} onChanged={() => loadData(true)} /> : null}
        {activeTab === 'data-management' ? <UsageDataManagementView /> : null}
      </div>
    </section>
  );
}

function UsageDataManagementView() {
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const { t, locale } = useI18n();
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<UsageRepairResult | null>(null);
  const [error, setError] = useState('');
  const [storage, setStorage] = useState<UsageStorageSettings | null>(null);
  const [limitDraft, setLimitDraft] = useState('0');
  const [loadingLimit, setLoadingLimit] = useState(true);
  const [savingLimit, setSavingLimit] = useState(false);
  const [shrinkDraft, setShrinkDraft] = useState('');
  const [shrinking, setShrinking] = useState(false);
  const [storageNotice, setStorageNotice] = useState('');
  const fmtInt = (n: number) => formatCachedNumber(locale, n, INT_OPTS);

  useEffect(() => {
    let disposed = false;
    getUsageStorageSettings()
      .then((next) => { if (!disposed) { setStorage(next); setLimitDraft(String(next.maxDatabaseSizeMb)); } })
      .catch((e) => { if (!disposed) setError(String(e)); })
      .finally(() => { if (!disposed) setLoadingLimit(false); });
    return () => { disposed = true; };
  }, []);

  const saveStorageLimit = async () => {
    const n = limitDraft.trim();
    const maxDatabaseSizeMb = Number(n);
    if (!/^\d+$/.test(n) || !Number.isSafeInteger(maxDatabaseSizeMb)) { setError(t('usage.dataManagement.storageInvalid')); return; }
    setSavingLimit(true); setError(''); setStorageNotice('');
    try {
      const next = await saveUsageStorageSettings({ maxDatabaseSizeMb });
      setStorage(next); setLimitDraft(String(next.maxDatabaseSizeMb));
      setStorageNotice(t(next.deletedRecords > 0 ? 'usage.dataManagement.storageSavedWithCleanup' : 'usage.dataManagement.storageSaved', { deleted: fmtInt(next.deletedRecords) }));
    } catch (e) { setError(String(e)); } finally { setSavingLimit(false); }
  };

  const shrinkDatabase = async () => {
    const n = shrinkDraft.trim();
    const targetDatabaseSizeMb = Number(n);
    if (!/^\d+$/.test(n) || !Number.isSafeInteger(targetDatabaseSizeMb) || targetDatabaseSizeMb <= 0) { setError(t('usage.dataManagement.shrinkInvalid')); return; }
    if (!await askConfirmation({ title: t('usage.dataManagement.shrinkConfirmTitle'), message: t('usage.dataManagement.shrinkConfirm', { size: targetDatabaseSizeMb }) })) return;
    setShrinking(true); setError(''); setStorageNotice('');
    try {
      const next = await shrinkUsageDatabase({ targetDatabaseSizeMb });
      setStorage(next);
      setStorageNotice(t(next.deletedRecords > 0 ? 'usage.dataManagement.shrinkSuccess' : 'usage.dataManagement.shrinkNoCleanup', { deleted: fmtInt(next.deletedRecords), size: formatStorageBytes(next.databaseSizeBytes) }));
    } catch (e) { setError(String(e)); } finally { setShrinking(false); }
  };

  const repair = async () => {
    if (!await askConfirmation({ title: t('usage.dataManagement.title'), message: t('usage.dataManagement.confirm') })) return;
    setRunning(true); setError(''); setResult(null);
    try {
      setResult(await repairUsageCacheRecords());
      setStorage(await getUsageStorageSettings());
    } catch (e) { setError(String(e)); } finally { setRunning(false); }
  };

  const busyAny = savingLimit || shrinking || running;

  return (
    <section className="panel surface-card usage-data-management-panel">
      {confirmationDialog}
      <div className="usage-data-management-heading">
        <div><Wrench size={20} aria-hidden="true" /><h2>{t('usage.dataManagement.title')}</h2></div>
        <span className="usage-data-management-badge">{t('usage.dataManagement.manualBadge')}</span>
      </div>

      <div className="surface-card usage-data-management-action usage-storage-limit-action">
        <div>
          <strong>{t('usage.dataManagement.storageTitle')}</strong>
          <span>{t('usage.dataManagement.storageDescription')}</span>
          {storage ? <small>{t('usage.dataManagement.storageCurrent', { size: formatStorageBytes(storage.databaseSizeBytes), records: compactNumber(storage.totalRecords) })}</small> : null}
        </div>
        <div className="usage-storage-limit-editor">
          <label>
            <input type="text" inputMode="numeric" pattern="[0-9]*" value={limitDraft} disabled={loadingLimit || busyAny} onChange={(e) => setLimitDraft(e.currentTarget.value)}
              onKeyDown={(e) => { if (e.key === 'Enter' && !loadingLimit && !busyAny) void saveStorageLimit(); }} aria-label={t('usage.dataManagement.storageInput')} />
            <span>{t('usage.dataManagement.storageUnit')}</span>
          </label>
          <button type="button" className="primary-button" onClick={() => void saveStorageLimit()} disabled={loadingLimit || busyAny}>{savingLimit ? t('usage.dataManagement.storageSaving') : t('usage.dataManagement.storageSave')}</button>
        </div>
      </div>

      <div className="surface-card usage-data-management-action">
        <div><strong>{t('usage.dataManagement.shrinkTitle')}</strong><span>{t('usage.dataManagement.shrinkDescription')}</span></div>
        <div className="usage-storage-limit-editor">
          <label>
            <input type="text" inputMode="numeric" pattern="[0-9]*" value={shrinkDraft} disabled={busyAny} onChange={(e) => setShrinkDraft(e.currentTarget.value)}
              onKeyDown={(e) => { if (e.key === 'Enter' && !busyAny) void shrinkDatabase(); }} placeholder={t('usage.dataManagement.shrinkPlaceholder')} aria-label={t('usage.dataManagement.shrinkInput')} />
            <span>{t('usage.dataManagement.storageUnit')}</span>
          </label>
          <button type="button" className="primary-button" onClick={() => void shrinkDatabase()} disabled={busyAny}>{shrinking ? t('usage.dataManagement.shrinking') : t('usage.dataManagement.shrinkRun')}</button>
        </div>
      </div>

      {storageNotice ? <MessageNotice tone="success" message={storageNotice} onDismiss={() => setStorageNotice('')} /> : null}

      <div className="surface-card usage-data-management-action">
        <div><strong>{t('usage.dataManagement.agentStorageTitle')}</strong><span>{t('ui.ux.usageAgentStorageMovedDesc')}</span></div>
        <button type="button" className="secondary-button" onClick={() => {
          try { window.sessionStorage.setItem('cpa-gui.agent-usage-initial-tab', 'storage'); } catch {}
          window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'agent-usage' }));
        }}>{t('ui.ux.usageSwitchToAgent')}</button>
      </div>

      <div className="surface-card usage-data-management-action">
        <div><strong>{t('usage.dataManagement.actionTitle')}</strong><span>{t('usage.dataManagement.actionDescription')}</span></div>
        <button type="button" className="primary-button" onClick={() => void repair()} disabled={busyAny}>{running ? t('usage.dataManagement.running') : t('usage.dataManagement.run')}</button>
      </div>

      {error ? <MessageNotice message={error} onDismiss={() => setError('')} /> : null}
      {result ? (
        <>
          <MessageNotice tone="success" message={t('usage.dataManagement.success', { repaired: result.repaired, deleted: result.deleted })} />
          <div className="usage-data-management-result">
            {[
              [t('usage.dataManagement.scanned'), fmtInt(result.scanned)],
              [t('usage.dataManagement.repaired'), fmtInt(result.repaired)],
              [t('usage.dataManagement.deleted'), fmtInt(result.deleted)],
              [t('usage.dataManagement.backup'), result.backupPath ?? '—', result.backupPath ?? undefined],
            ].map(([label, val, title]) => (
              <div className="surface-card usage-data-management-result-item" key={label as string}><span>{label}</span><strong title={title}>{val}</strong></div>
            ))}
          </div>
        </>
      ) : null}
    </section>
  );
}

function UsageStatGrid({ overview }: { overview: UsageOverview }) {
  const { t } = useI18n();
  const cards = [
    { key: 'requests', tone: 'requests', label: t('usage.stat.requests'), value: compactNumber(overview.totalRequests), metaTitle: t('usage.stat.requestMetaTitle', { total: compactNumber(overview.totalRequests), success: compactNumber(overview.successCount), failed: compactNumber(overview.failureCount), canceled: compactNumber(overview.canceledCount) }) },
    { key: 'speed', tone: 'speed', label: t('usage.stat.tps'), value: overview.tpsSampleCount > 0 ? overview.tps.toFixed(1) : '—', metaTitle: t(getSpeedMode() === 'total' ? 'usage.stat.performanceMetaTitleEndToEnd' : 'usage.stat.performanceMetaTitle', { tps: overview.tpsSampleCount > 0 ? overview.tps.toFixed(1) : '—', samples: compactNumber(overview.tpsSampleCount), rpm: overview.rpm.toFixed(2), latency: Math.round(overview.averageLatencyMs) }) },
    { key: 'tokens', tone: 'tokens', label: t('usage.stat.tokens'), value: compactNumber(overview.totalTokens), metaTitle: t('usage.stat.tokenMetaTitle', { input: compactNumber(overview.inputTokens), output: compactNumber(overview.outputTokens), reasoning: compactNumber(overview.reasoningTokens), cache: compactNumber(overview.cacheReadTokens) }) },
    { key: 'success', tone: 'success', label: t('usage.stat.successRate'), value: `${overview.successRate.toFixed(1)}%`, metaTitle: t('usage.stat.successMetaTitle', { success: compactNumber(overview.successCount), failed: compactNumber(overview.failureCount), canceled: compactNumber(overview.canceledCount) }) },
    { key: 'cache', tone: 'cache', label: t('usage.stat.cacheHitRate'), value: `${(overview.cacheHitRate * 100).toFixed(1)}%`, metaTitle: t('usage.stat.cacheHitMetaTitle', { rate: (overview.cacheHitRate * 100).toFixed(1), hit: compactNumber(overview.cacheReadTokens), input: compactNumber(overview.inputTokens) }) },
    { key: 'cost', tone: 'cost', label: t('usage.stat.estimatedCost'), value: formatUsd(overview.estimatedCost), metaTitle: t('usage.stat.costMetaTitle', { priced: compactNumber(overview.pricedRequests), total: compactNumber(overview.totalRequests), unpriced: compactNumber(Math.max(overview.totalRequests - overview.pricedRequests, 0)) }) },
  ];
  return (
    <div className="surface-card usage-stat-grid">
      {cards.map(({ key, tone, label, value, metaTitle }) => (
        <article className={`panel usage-stat-card tone-${tone}`} key={key} title={metaTitle}>
          <span className="usage-stat-card-label">{label}</span>
          <strong className="usage-stat-card-value">{value}</strong>
        </article>
      ))}
    </div>
  );
}

function OverviewView({ overview, range }: { overview: UsageOverview; range?: Pick<UsageQuery, 'start' | 'end'> }) {
  const { t } = useI18n();
  return (
    <div className="usage-overview-layout">
      <UsageStatGrid overview={overview} />
      <UsageOverviewPanels>
        <section className="panel surface-card usage-trend-panel">
          <div className="usage-section-heading"><div><strong>{t('usage.trend.title')}</strong></div></div>
          <UsageTrend points={overview.timeline} range={range} />
        </section>
        <TokenComposition overview={overview} />
      </UsageOverviewPanels>
    </div>
  );
}

function UsageOverviewPanels({ children }: { children: ReactNode }) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [scale, setScale] = useState(1);
  useLayoutEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    let frame = 0;
    const measure = () => {
      const { width, height } = container.getBoundingClientRect();
      if (width <= 0 || height <= 0) return;
      const next = Math.min(1, width / 900, height / 420);
      setScale((cur) => (Math.abs(cur - next) < 0.001 ? cur : next));
    };
    const schedule = () => { cancelAnimationFrame(frame); frame = requestAnimationFrame(measure); };
    measure();
    const ro = new ResizeObserver(schedule);
    ro.observe(container);
    window.addEventListener('resize', schedule);
    return () => { cancelAnimationFrame(frame); ro.disconnect(); window.removeEventListener('resize', schedule); };
  }, []);
  return <div className="usage-overview-panels" ref={containerRef} style={{ '--usage-overview-scale': scale } as CSSProperties}><div className="usage-overview-canvas">{children}</div></div>;
}

function UsageTrend({ points, range }: { points: TimelinePoint[]; range?: Pick<UsageQuery, 'start' | 'end'> }) {
  const { t, locale } = useI18n();
  const [hoveredRatio, setHoveredRatio] = useState<number | null>(null);
  const [hiddenModels, setHiddenModels] = useState<string[]>([]);
  const plotRef = useRef<HTMLDivElement>(null);
  const [plotWidth, setPlotWidth] = useState(0);
  const series = useMemo(() => buildUsageTrendSeries(points, range), [points, range?.start, range?.end]);
  const hiddenKeys = useMemo(() => new Set(hiddenModels), [hiddenModels]);
  useEffect(() => {
    const available = new Set(series.models.map((m) => m.key));
    setHiddenModels((cur) => {
      const next = cur.filter((k) => available.has(k));
      return next.length === cur.length && next.every((k, i) => k === cur[i]) ? cur : next;
    });
  }, [series.models]);

  const count = series.points.length;
  useLayoutEffect(() => {
    const plot = plotRef.current;
    if (!plot) return;
    let frame = 0;
    const measure = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const next = Math.max(0, Math.round(plot.getBoundingClientRect().width));
        setPlotWidth((cur) => (cur === next ? cur : next));
      });
    };
    measure();
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    ro?.observe(plot);
    window.addEventListener('resize', measure);
    return () => { cancelAnimationFrame(frame); ro?.disconnect(); window.removeEventListener('resize', measure); };
  }, [count > 0]);

  useEffect(() => { if (count === 0) setHoveredRatio(null); }, [count === 0]);

  useEffect(() => {
    if (hoveredRatio == null) return undefined;
    const onWindowPointerMove = (event: PointerEvent) => {
      if (event.clientX === 0 && event.clientY === 0) return;
      const plot = plotRef.current;
      if (!plot || !isClientPointInsideRect(event.clientX, event.clientY, plot.getBoundingClientRect())) setHoveredRatio(null);
    };
    window.addEventListener('pointermove', onWindowPointerMove);
    return () => window.removeEventListener('pointermove', onWindowPointerMove);
  }, [hoveredRatio == null]);

  const chart = useMemo(() => {
    const stacked = series.points.map((p) => stackModelTokens(p, series.models, hiddenKeys));
    const maxTokens = niceCeiling(stacked.reduce((m, layers) => Math.max(m, layers[layers.length - 1]?.y1 ?? 0), 1));
    const [VIEWBOX_W, PT, UH] = [1000, 8, 138];
    const baseY = PT + UH;
    const colorByKey = new Map(series.models.map((m) => [m.key, m.color]));
    const start = series.points[0]?.start ?? new Date(0);
    const end = series.points[count - 1]?.end ?? start;
    const bars = series.points.map((p, i) => {
      const left = trendTimePosition(p.start, start, end) * VIEWBOX_W;
      const right = trendTimePosition(p.end, start, end) * VIEWBOX_W;
      const gap = Math.min((right - left) * 0.2, 6);
      const width = Math.max(1, right - left - gap);
      return {
        x: Math.max(0, Math.min(VIEWBOX_W - width, left + gap / 2)), width, center: (left + right) / 2,
        layers: stacked[i].filter((l) => l.tokens > 0).map((l) => ({
          ...l, y: maxTokens > 0 ? baseY - (l.y1 / maxTokens) * UH : baseY, height: (l.tokens / maxTokens) * UH, color: colorByKey.get(l.key),
        })),
      };
    });
    const compactSameDay = start.toDateString() === end.toDateString();
    const timeTicks = trendTimeAxisTicks(start, end, plotWidth, (compactSameDay ? 68 : 112) * 1.5);
    return {
      maxTokens, stacked, bars, start, end, yTicks: trendAxisTicks(maxTokens), timeTicks, compactSameDay,
      showAxisTime: timeTicks.length > 1 && timeTicks[1].getTime() - timeTicks[0].getTime() < 86_400_000, baseY, PT, UH,
    };
  }, [count, hiddenKeys, series, plotWidth]);

  if (count === 0) return <UsageEmpty />;

  const modelLabel = (key: string, fallback: string) => (key === OTHER_TREND_MODEL_KEY ? t('usage.trend.other') : fallback);
  const hoveredIndex = hoveredRatio == null ? -1 : trendPointIndexAtRatio(series.points, chart.start, chart.end, hoveredRatio);

  const handlePointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    if (rect.width > 0 && count > 0) setHoveredRatio(clampTrendRatio((e.clientX - rect.left) / rect.width));
  };
  const handlePointerLeave = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) return;
    if (isClientPointInsideRect(e.clientX, e.clientY, e.currentTarget.getBoundingClientRect()) || (e.clientX === 0 && e.clientY === 0)) return;
    setHoveredRatio(null);
  };
  const handleKeyDown = (e: KeyboardEvent) => {
    if (!count) return;
    if (e.key === 'Escape') { setHoveredRatio(null); return; }
    const idx = e.key === 'ArrowLeft' ? (hoveredIndex <= 0 ? count - 1 : hoveredIndex - 1)
      : e.key === 'ArrowRight' ? (hoveredIndex < 0 || hoveredIndex >= count - 1 ? 0 : hoveredIndex + 1)
      : e.key === 'Home' ? 0 : e.key === 'End' ? count - 1 : -1;
    if (idx >= 0) { e.preventDefault(); setHoveredRatio((chart.bars[idx]?.center ?? 0) / 1000); }
  };

  const active = hoveredIndex >= 0 && hoveredIndex < count ? series.points[hoveredIndex] : null;
  const activeStacked = hoveredIndex >= 0 && chart.stacked[hoveredIndex] ? chart.stacked[hoveredIndex] : [];
  const activeViewboxX = hoveredIndex >= 0 ? (chart.bars[hoveredIndex]?.center ?? 0) : 0;
  const activePercent = activeViewboxX / 10;
  const activeLayers = [...activeStacked].filter((l) => l.tokens > 0).sort((a, b) => b.tokens - a.tokens);
  const activeTotal = activeStacked[activeStacked.length - 1]?.y1 ?? 0;

  return (
    <div className="usage-trend-wrapper">
      <div className="usage-trend-toolbar">
        <div className="usage-trend-legend" role="group" aria-label={t('usage.trend.aria')}>
          {series.models.map((m) => {
            const isHidden = hiddenKeys.has(m.key);
            return (
              <button type="button" key={m.key} className={`usage-trend-legend-item${isHidden ? ' is-hidden' : ''}`} aria-pressed={!isHidden}
                onClick={() => setHiddenModels((cur) => (cur.includes(m.key) ? cur.filter((k) => k !== m.key) : [...cur, m.key]))}>
                <span className="usage-trend-swatch" style={{ background: m.color }} />
                <span>{modelLabel(m.key, m.label)}</span>
              </button>
            );
          })}
        </div>
      </div>
      <div className="usage-trend-chart">
        <div className="usage-trend-y-axis" aria-hidden="true">
          {chart.yTicks.map((tick) => <span key={tick} style={{ top: `${((chart.baseY - (tick / chart.maxTokens) * chart.UH) / 154) * 100}%` }}>{compactNumber(tick)}</span>)}
        </div>
        <div ref={plotRef} className="usage-trend-plot" tabIndex={0} role="region" aria-label={t('usage.trend.aria')}
          onPointerMove={handlePointerMove} onPointerLeave={handlePointerLeave} onPointerCancel={handlePointerLeave} onKeyDown={handleKeyDown}>
          <svg viewBox="0 0 1000 154" preserveAspectRatio="none" className="usage-trend-svg">
            {chart.yTicks.map((tick) => {
              const y = chart.baseY - (tick / chart.maxTokens) * chart.UH;
              return <line key={`grid-${tick}`} x1="0" y1={y} x2="1000" y2={y} className={tick === 0 ? 'usage-trend-baseline' : 'usage-trend-grid'} />;
            })}
            {chart.bars.map((bar, i) => (
              <g key={series.points[i].hour} className={`usage-trend-bar${active && i === hoveredIndex ? ' is-active' : ''}`}>
                {bar.layers.map((l) => <rect key={l.key} x={bar.x} y={l.y} width={bar.width} height={l.height} fill={l.color} />)}
              </g>
            ))}
            {active ? <g className="usage-trend-active-mark"><line x1={activeViewboxX} y1={chart.PT} x2={activeViewboxX} y2={chart.baseY} className="usage-trend-cursor-line" /></g> : null}
          </svg>
          {active ? (
            <div className={`usage-trend-tooltip${activePercent > 62 ? ' is-left' : ' is-right'}`} data-theme-surface="overlay" style={{ left: `${activePercent}%` }}>
              <div className="usage-trend-tooltip-header">
                <strong>{formatTrendRangeLabel(active, locale, series.bucket)}</strong>
                <span className="usage-trend-tooltip-total">{compactNumber(activeTotal)} {t('usage.trend.tooltip.tokens')}</span>
              </div>
              {activeLayers.length > 0 ? (
                <div className="usage-trend-tooltip-list">
                  {activeLayers.map((layer) => {
                    const m = series.models.find((x) => x.key === layer.key);
                    return (
                      <div key={layer.key} className="usage-trend-tooltip-row">
                        <span className="usage-trend-swatch" style={{ background: m?.color }} />
                        <span className="usage-trend-tooltip-label">{modelLabel(layer.key, m?.label ?? layer.key)}</span>
                        <b>{compactNumber(layer.tokens)}</b>
                      </div>
                    );
                  })}
                </div>
              ) : <div className="usage-trend-tooltip-empty">{t('usage.unit.tokens')}: 0</div>}
            </div>
          ) : null}
        </div>
        <div className="usage-trend-x-axis" aria-hidden="true">
          {chart.timeTicks.map((date, i) => {
            const posClass = i === 0 ? 'is-start' : i === chart.timeTicks.length - 1 ? 'is-end' : 'is-mid';
            return (
              <span key={date.getTime()} className={posClass} style={posClass === 'is-mid' ? { left: `${trendTimePosition(date, chart.start, chart.end) * 100}%` } : undefined}
                title={formatCachedDate(locale, date, FULL_DT_OPTS)}>
                {formatTrendAxisLabel({ start: date }, series.bucket, locale, { compactSameDay: chart.compactSameDay, showTime: chart.showAxisTime })}
              </span>
            );
          })}
        </div>
      </div>
      <span className="sr-only" aria-live="polite">{active ? `${formatTrendRangeLabel(active, locale, series.bucket)}: ${compactNumber(activeTotal)} ${t('usage.unit.tokens')}` : ''}</span>
    </div>
  );
}

function TokenComposition({ overview }: { overview: UsageOverview }) {
  const { t, locale } = useI18n();
  const composition = calculateTokenComposition(overview);
  const unpricedRequests = Math.max(overview.totalRequests - overview.pricedRequests, 0);
  const labels = {
    input: t('usage.token.uncachedInput'), 'cache-read': t('usage.token.cacheRead'),
    'cache-creation': t('usage.token.cacheWrite'), output: t('usage.token.output'),
  };
  return (
    <section className="panel surface-card usage-health-panel" aria-labelledby="usage-token-title">
      <div className="usage-section-heading"><strong id="usage-token-title">{t('usage.token.title')}</strong></div>
      <div className="usage-token-content">
        <div className="usage-token-composition">
          <div className="usage-token-donut">
            <svg viewBox="0 0 200 200" aria-hidden="true">
              <circle className="usage-token-donut-track" cx="100" cy="100" r="80" />
              {composition.segments.filter((s) => s.value > 0).map(({ key, percent, offset }) => {
                const gap = percent === 100 ? 0 : Math.min(0.7, percent / 6);
                return <circle className={`usage-token-donut-segment tone-${key}`} key={key} cx="100" cy="100" r="80" pathLength="100"
                  strokeDasharray={`${percent - gap} ${100 - percent + gap}`} strokeDashoffset={-offset - gap / 2} transform="rotate(-90 100 100)" />;
              })}
            </svg>
            <div className="usage-token-donut-label"><strong>{composition.cacheShare.toFixed(1)}%</strong><span>{t('usage.token.cacheShare')}</span></div>
          </div>
          <dl className="usage-token-breakdown">
            {composition.segments.map(({ key, value, percent }) => (
              <div className={`usage-token-row tone-${key}`} key={key}>
                <dt className="usage-token-name"><i aria-hidden="true" />{labels[key]}</dt>
                <dd className="usage-token-measurement">
                  <div className="usage-token-vals">
                    <span className="usage-token-count" title={formatCachedNumber(locale, value, INT_OPTS)}>{compactNumber(value)}</span>
                    <span className="usage-token-pct">{percent.toFixed(1)}%</span>
                  </div>
                  <div className="usage-token-bar-track" aria-hidden="true"><div className="usage-token-bar-fill" style={{ width: `${percent}%` }} /></div>
                </dd>
              </div>
            ))}
          </dl>
        </div>
        <div className="usage-token-notes">
          <span>{t('usage.token.input')} <b>{compactNumber(overview.inputTokens)}</b></span>
          <span>{t('usage.token.output')} <b>{compactNumber(overview.outputTokens)}</b></span>
          <span title={t('usage.token.reasoningNote')}>{t('usage.token.reasoning')} <b>{compactNumber(overview.reasoningTokens)}</b></span>
          <span>{t('usage.stat.cacheHitRate')} <b>{(overview.cacheHitRate * 100).toFixed(1)}%</b></span>
        </div>
        <div className="usage-token-context">
          <section className="usage-token-context-group usage-token-results surface-sunken" aria-labelledby="usage-token-results-title">
            <h3 id="usage-token-results-title"><Activity size={14} aria-hidden="true" />{t('usage.token.requestStatus')}</h3>
            <dl className="usage-token-context-metrics">
              <div className="tone-success"><dt>{t('usage.result.success')}</dt><dd>{compactNumber(overview.successCount)}</dd></div>
              <div className="tone-failed"><dt>{t('usage.result.failed')}</dt><dd>{compactNumber(overview.failureCount)}</dd></div>
              <div><dt>{t('usage.result.canceled')}</dt><dd>{compactNumber(overview.canceledCount)}</dd></div>
            </dl>
          </section>
          <section className="usage-token-context-group surface-sunken" aria-labelledby="usage-token-performance-title">
            <h3 id="usage-token-performance-title"><Gauge size={14} aria-hidden="true" />{t('usage.token.performance')}</h3>
            <dl className="usage-token-context-metrics">
              <div><dt>{t('usage.stat.rpm')}</dt><dd>{overview.rpm.toFixed(2)}</dd></div>
              <div><dt>{t('usage.stat.averageLatency')}</dt><dd>{compactDuration(overview.averageLatencyMs)}</dd></div>
            </dl>
          </section>
          <section className="usage-token-context-group surface-sunken" aria-labelledby="usage-token-pricing-title" title={t(unpricedRequests > 0 ? 'usage.token.pricingNeedsUpdate' : 'usage.stat.costNote')}>
            <h3 id="usage-token-pricing-title"><Wallet size={14} aria-hidden="true" />{t('usage.token.pricing')}</h3>
            <dl className="usage-token-context-metrics">
              <div><dt>{t('usage.token.priced')}</dt><dd>{compactNumber(overview.pricedRequests)}</dd></div>
              <div><dt>{t('usage.token.unpriced')}</dt><dd>{compactNumber(unpricedRequests)}</dd></div>
            </dl>
          </section>
        </div>
      </div>
    </section>
  );
}

const emptyPriceDraft = (): PriceDraft => ({ model: '', prompt: '', completion: '', cacheRead: '', cacheCreation: '' });
const priceDraftFor = (model = '', p?: ModelPrice | null): PriceDraft => ({
  model, prompt: p ? String(p.prompt) : '', completion: p ? String(p.completion) : '', cacheRead: p ? String(p.cacheRead) : '', cacheCreation: p ? String(p.cacheCreation) : '',
});
const parsePrice = (v: string) => { const n = Number(v); return Number.isFinite(n) && n >= 0 ? n : 0; };
const formatRate = (v: number | undefined) => (Number.isFinite(v) ? `$${Number(v).toFixed(4)}` : '—');
const formatMicroUsd = (a: number) => (!Number.isFinite(a) ? '—' : `$${a.toFixed(a >= 0.01 ? 4 : a >= 0.0001 ? 6 : 8)}`);
const realisedUnitPrice = (cost: number, tokens: number) => (tokens > 0 && Number.isFinite(cost) ? formatMicroUsd((cost / tokens) * 1000) : null);
const priceStatus = (p: ModelPrice | null): 'manual' | 'synced' | 'unpriced' => (!p ? 'unpriced' : p.source === 'manual' ? 'manual' : 'synced');
const emptyDraft = (d: PriceDraft) => !d.model && !d.prompt && !d.completion && !d.cacheRead && !d.cacheCreation;

const RATE_FIELDS = [
  { key: 'prompt', labelKey: 'usage.pricing.prompt', shortKey: 'usage.pricing.shortPrompt', required: true },
  { key: 'completion', labelKey: 'usage.pricing.completion', shortKey: 'usage.pricing.shortCompletion', required: true },
  { key: 'cacheRead', labelKey: 'usage.pricing.cacheRead', shortKey: 'usage.pricing.shortCacheRead', required: false },
  { key: 'cacheCreation', labelKey: 'usage.pricing.cacheCreation', shortKey: 'usage.pricing.shortCacheCreation', required: false },
] as const satisfies readonly { key: keyof PriceDraft; labelKey: MessageKey; shortKey: MessageKey; required: boolean }[];

function PricingView({ pricing, query, onChanged }: { pricing: UsagePricing; query: UsageQuery; onChanged: () => void | Promise<void> }) {
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const { t } = useI18n();
  const [search, setSearch] = useState('');
  const [draft, setDraft] = useState<PriceDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [applyingSync, setApplyingSync] = useState(false);
  const [syncSource, setSyncSource] = useState<'models-dev' | 'litellm'>(() => {
    try { return usagePreferences.getItem('cpa-gui.pricing-sync-source.v1') === 'litellm' ? 'litellm' : 'models-dev'; } catch { return 'models-dev'; }
  });
  const [syncPreview, setSyncPreview] = useState<ModelPriceSyncPreview | null>(null);
  const [syncDrafts, setSyncDrafts] = useState<SyncPriceDraft[]>([]);
  const [syncError, setSyncError] = useState('');
  const { notice, revision, showNotice, clearNotice } = useAppNotice();
  const modelInputRef = useRef<HTMLInputElement | null>(null);

  const keyword = search.trim().toLowerCase();
  const visibleRows = pricing.rows.filter((r) => !keyword || r.model.toLowerCase().includes(keyword));
  const unpricedCount = pricing.rows.filter((r) => !r.price).length;
  const coverageRatio = pricing.totalRequests > 0 ? Math.min(1, Math.max(0, pricing.pricedRequests / pricing.totalRequests)) : 0;
  const creatingPrice = draft ? emptyDraft(draft) : false;
  useLayoutEffect(() => { if (creatingPrice) modelInputRef.current?.focus(); }, [creatingPrice]);

  const savePrice = async () => {
    if (!draft?.model.trim()) { showNotice({ key: 'usage.pricing.modelRequired' }, 'error'); return; }
    setSaving(true); clearNotice();
    try {
      await saveUsageModelPrice({
        price: {
          model: draft.model.trim(), prompt: parsePrice(draft.prompt), completion: parsePrice(draft.completion),
          cacheRead: parsePrice(draft.cacheRead), cacheCreation: parsePrice(draft.cacheCreation),
          promptConfigured: draft.prompt.trim() !== '', completionConfigured: draft.completion.trim() !== '',
          cacheReadConfigured: draft.cacheRead.trim() !== '', cacheCreationConfigured: draft.cacheCreation.trim() !== '',
          source: 'manual', sourceModelId: '', updatedAtMs: 0,
        },
      });
      setDraft(null); showNotice({ key: 'usage.pricing.saved' }); await onChanged();
    } catch (e) { showNotice(String(e), 'error'); } finally { setSaving(false); }
  };

  const deletePrice = async (model: string) => {
    if (!await askConfirmation({ title: t('common.delete'), message: t('usage.pricing.deleteConfirm', { model }), confirmText: t('common.delete'), variant: 'danger' })) return;
    clearNotice();
    try {
      await deleteUsageModelPrice({ model });
      setDraft((cur) => (cur?.model === model ? null : cur));
      showNotice({ key: 'usage.pricing.deleted' }); await onChanged();
    } catch (e) { showNotice(String(e), 'error'); }
  };

  const previewPrices = async () => {
    setSyncing(true); setSyncError(''); clearNotice();
    try {
      const preview = await previewUsageModelPrices({ query, source: syncSource });
      const existing = new Map(pricing.rows.map((r) => [r.model.toLowerCase(), r.price]));
      setSyncPreview(preview);
      setSyncDrafts(preview.matches.map((price) => ({
        selected: existing.get(price.model.toLowerCase())?.source !== 'manual', price,
        prompt: String(price.prompt), completion: String(price.completion), cacheRead: String(price.cacheRead), cacheCreation: String(price.cacheCreation),
      })));
    } catch (e) { showNotice(String(e), 'error'); } finally { setSyncing(false); }
  };

  const applySyncPrices = async () => {
    const selected = syncDrafts.filter((i) => i.selected);
    if (!selected.length) return;
    const valid = (v: string) => v.trim() !== '' && Number.isFinite(Number(v)) && Number(v) >= 0;
    if (selected.some((i) => !valid(i.prompt) || !valid(i.completion) || (i.cacheRead.trim() !== '' && !valid(i.cacheRead)) || (i.cacheCreation.trim() !== '' && !valid(i.cacheCreation)))) {
      setSyncError(t('usage.pricing.syncInvalid')); return;
    }
    setApplyingSync(true); setSyncError(''); clearNotice();
    try {
      const res = await applyUsageModelPrices({
        prices: selected.map((i): ModelPrice => ({
          ...i.price, prompt: Number(i.prompt), completion: Number(i.completion),
          cacheRead: i.cacheRead.trim() === '' ? 0 : Number(i.cacheRead), cacheCreation: i.cacheCreation.trim() === '' ? 0 : Number(i.cacheCreation),
          cacheReadConfigured: i.cacheRead.trim() !== '', cacheCreationConfigured: i.cacheCreation.trim() !== '',
        })),
      });
      setSyncPreview(null); showNotice({ key: 'usage.pricing.syncResult', variables: { imported: res.imported } }); await onChanged();
    } catch (e) { setSyncError(String(e)); } finally { setApplyingSync(false); }
  };

  const updateSyncDraft = (idx: number, patch: Partial<SyncPriceDraft>) => setSyncDrafts((cur) => cur.map((item, i) => (i === idx ? { ...item, ...patch } : item)));
  const setAllSyncSelected = (selected: boolean) => setSyncDrafts((cur) => cur.map((item) => ({ ...item, selected })));
  const changeSyncSource = (s: 'models-dev' | 'litellm') => { setSyncSource(s); try { usagePreferences.setItem('cpa-gui.pricing-sync-source.v1', s); } catch {} };
  const openEditor = (model: string, price: ModelPrice | null) => setDraft(priceDraftFor(model, price));
  const previousPrice = draft?.model ? pricing.rows.find((r) => r.model === draft.model)?.price ?? null : null;
  const selectedSyncCount = syncDrafts.filter((i) => i.selected).length;
  const allSyncSelected = syncDrafts.length > 0 && selectedSyncCount === syncDrafts.length;

  return (
    <section className="panel surface-card usage-pricing-panel">
      {confirmationDialog}
      <div className="usage-pricing-toolbar">
        <div className="usage-pricing-summary">
          <span className="usage-pricing-summary-label">{t('usage.pricing.cost')}</span>
          <strong className="usage-pricing-summary-value">{formatUsd(pricing.totalCost)}</strong>
          <div className="usage-pricing-coverage">
            <div className="usage-pricing-coverage-track" role="progressbar" aria-label={t('usage.pricing.coverageLabel')} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(coverageRatio * 100)}
              title={t('usage.pricing.coverageValue', { priced: compactNumber(pricing.pricedRequests), total: compactNumber(pricing.totalRequests) })}>
              <span className="usage-pricing-coverage-fill" style={{ width: `${coverageRatio * 100}%` }} />
            </div>
            <span className="usage-pricing-coverage-text">
              {t('usage.pricing.coverageValue', { priced: compactNumber(pricing.pricedRequests), total: compactNumber(pricing.totalRequests) })}
              {' · '}
              {t('usage.pricing.savedPrices', { count: compactNumber(pricing.savedPrices) })}
            </span>
          </div>
        </div>
        <div className="usage-pricing-actions">
          <div className="usage-pricing-action-group">
            <div className="usage-pricing-search search-control" data-size="default">
              <Search size={16} aria-hidden="true" />
              <input value={search} onChange={(e) => setSearch(e.currentTarget.value)} placeholder={t('usage.pricing.search')} aria-label={t('usage.pricing.search')} />
            </div>
            <button type="button" className="secondary-button compact-button usage-pricing-add" onClick={() => setDraft(emptyPriceDraft())}><Plus size={14} aria-hidden="true" />{t('usage.pricing.add')}</button>
          </div>
          <div className="usage-pricing-action-group usage-pricing-sync-group">
            <Select value={syncSource} onChange={(e) => changeSyncSource(e.currentTarget.value as 'models-dev' | 'litellm')} aria-label={t('usage.pricing.syncSource')}>
              <option value="models-dev">Models.dev</option>
              <option value="litellm">LiteLLM</option>
            </Select>
            <button type="button" className="primary-button compact-button usage-pricing-sync-button" disabled={syncing} title={t('usage.pricing.syncHelp')} onClick={() => void previewPrices()}>
              <RefreshCw size={14} aria-hidden="true" className={syncing ? 'usage-pricing-sync-spin' : undefined} />
              {syncing ? t('usage.pricing.syncing') : t('usage.pricing.syncButton')}
            </button>
          </div>
        </div>
      </div>

      <FloatingNotice key={revision} notice={notice} onDismiss={clearNotice} />
      {unpricedCount > 0 && visibleRows.length > 0 ? <p className="usage-pricing-hint">{t('usage.pricing.unpriced')}</p> : null}

      {visibleRows.length ? (
        <ul className="usage-pricing-list" aria-label={t('usage.tab.pricing')}>
          {visibleRows.map((row) => {
            const status = priceStatus(row.price);
            const unitRate = row.price ? realisedUnitPrice(row.estimatedCost, row.totalTokens) : null;
            return (
              <li key={row.model} className="usage-pricing-card" data-status={status} tabIndex={0} onClick={() => openEditor(row.model, row.price)}
                onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); openEditor(row.model, row.price); } }}>
                <div className="usage-pricing-card-main">
                  <div className="usage-pricing-identity">
                    <strong className="usage-pricing-model" title={row.model}>{row.model}</strong>
                    <span className={`usage-pricing-chip is-${status}`}>{t(status === 'manual' ? 'usage.pricing.statusManual' : status === 'synced' ? 'usage.pricing.statusSynced' : 'usage.pricing.statusUnpriced')}</span>
                  </div>
                  <div className="usage-pricing-identity-meta">
                    <span>{t('usage.pricing.requests')} <b>{compactNumber(row.requests)}</b></span>
                    <span>{compactNumber(row.totalTokens)} {t('usage.unit.tokens')}</span>
                    {unitRate ? <span className="usage-pricing-unit-price">{t('usage.pricing.realisedRate', { rate: unitRate })}</span> : null}
                    {status === 'synced' && row.price ? <span className="usage-pricing-source" title={row.price.sourceModelId || row.price.source}>{t('usage.pricing.syncedFrom', { source: row.price.sourceModelId || row.price.source })}</span> : null}
                  </div>
                </div>
                {row.price ? (
                  <dl className="usage-pricing-rates">
                    {RATE_FIELDS.map(({ key, labelKey, shortKey }) => (
                      <div key={key} className="usage-pricing-rate" data-empty={row.price![key] <= 0}>
                        <dt title={t(labelKey)}>{t(shortKey)}<small>{t('usage.pricing.perMillion')}</small></dt>
                        <dd>{formatRate(row.price![key])}</dd>
                      </div>
                    ))}
                  </dl>
                ) : (
                  <button type="button" className="secondary-button compact-button usage-pricing-set-price" onClick={(e) => { e.stopPropagation(); openEditor(row.model, null); }}>{t('usage.pricing.setPrice')}</button>
                )}
                <div className="usage-pricing-card-side">
                  <div className="usage-pricing-cost" data-empty={!row.price}>
                    <span>{t('usage.pricing.estimated')}</span>
                    <strong>{row.price ? formatUsd(row.estimatedCost) : t('usage.pricing.unpriced')}</strong>
                  </div>
                  <div className="usage-price-row-actions">
                    <button type="button" className="icon-button quiet" title={t('common.edit')} aria-label={`${t('common.edit')}: ${row.model}`} onClick={(e) => { e.stopPropagation(); openEditor(row.model, row.price); }}><Pencil size={14} aria-hidden="true" /></button>
                    {row.price?.source === 'manual' ? (
                      <button type="button" className="icon-button danger" title={t('common.delete')} aria-label={`${t('common.delete')}: ${row.model}`} onClick={(e) => { e.stopPropagation(); void deletePrice(row.model); }}><Trash2 size={14} aria-hidden="true" /></button>
                    ) : null}
                  </div>
                </div>
              </li>
            );
          })}
        </ul>
      ) : keyword ? <p className="usage-pricing-empty">{t('usage.pricing.noMatch', { keyword: search.trim() })}</p> : <UsageEmpty />}

      {draft ? (
        <Dialog className="usage-price-drawer-dialog" backdropClassName="usage-price-drawer-backdrop" labelledBy="usage-price-drawer-title" dismissOnBackdrop initialFocusRef={modelInputRef} onClose={() => { if (!saving) setDraft(null); }} closeDisabled={saving}>
          <header className="usage-price-drawer-header"><div><h2 id="usage-price-drawer-title">{t(creatingPrice ? 'usage.pricing.editorCreate' : 'usage.pricing.editorTitle')}</h2><p>{t('usage.pricing.editorSubtitle')}</p></div></header>
          <div className="usage-price-drawer-body">
            <label className="usage-price-field">
              <span>{t('usage.pricing.editorModel')}</span>
              <input ref={modelInputRef} value={draft.model} readOnly={!creatingPrice} onChange={(e) => setDraft({ ...draft, model: e.currentTarget.value })} placeholder={t('usage.pricing.editorModelPlaceholder')} />
            </label>
            <div className="usage-price-drawer-grid">
              {RATE_FIELDS.map((field) => (
                <label key={field.key} className="usage-price-field">
                  <span>{t(field.labelKey)}</span>
                  <input type="number" min="0" step="0.0001" inputMode="decimal" value={draft[field.key]} onChange={(e) => setDraft({ ...draft, [field.key]: e.currentTarget.value })} placeholder={field.required ? '0.0000' : t('usage.pricing.optional')} />
                  {previousPrice ? <small className="usage-price-previous">{t('usage.pricing.previous', { value: formatRate(previousPrice[field.key]) })}</small> : null}
                </label>
              ))}
            </div>
            <div className="usage-price-notes">
              <p className="usage-price-cost-preview">{t('usage.pricing.rateNote')}</p>
              <p className="usage-price-tier-note">{t('usage.pricing.tierNote')}</p>
            </div>
          </div>
          <footer className="usage-price-drawer-footer">
            {previousPrice ? <button type="button" className="secondary-button compact-button usage-price-drawer-delete" disabled={saving} onClick={() => void deletePrice(draft.model)}><Trash2 size={14} aria-hidden="true" />{t('usage.pricing.deleteAction')}</button> : <span />}
            <div className="usage-price-drawer-actions">
              <button type="button" className="secondary-button compact-button" disabled={saving} onClick={() => setDraft(null)}>{t('common.cancel')}</button>
              <button type="button" className="primary-button compact-button" disabled={saving} onClick={() => void savePrice()}>{saving ? t('usage.pricing.saving') : t('common.save')}</button>
            </div>
          </footer>
        </Dialog>
      ) : null}

      {syncPreview ? (
        <Dialog className="usage-price-sync-dialog" labelledBy="usage-price-sync-title" onClose={() => setSyncPreview(null)} closeDisabled={applyingSync}>
          <header className="usage-price-sync-header">
            <div><h2 id="usage-price-sync-title">{t('usage.pricing.syncPreview')}</h2><a href={syncPreview.sourceUrl} target="_blank" rel="noreferrer">{syncPreview.source}</a></div>
            <div className="usage-price-sync-counts">
              <span className="usage-price-sync-count is-matched"><b>{syncDrafts.length}</b> {t('usage.pricing.matchedLabel')}</span>
              <span className="usage-price-sync-count is-unmatched"><b>{syncPreview.unmatched.length}</b> {t('usage.pricing.unmatchedLabel')}</span>
            </div>
            <button type="button" className="icon-button quiet" aria-label={t('common.close')} disabled={applyingSync} onClick={() => setSyncPreview(null)}><X size={16} /></button>
          </header>
          <p className="usage-price-sync-note">{t('usage.pricing.syncNote')}</p>
          <div className="usage-price-sync-controls">
            <label className="usage-price-sync-selectall">
              <Checkbox checked={allSyncSelected} disabled={applyingSync || !syncDrafts.length} onChange={(e) => setAllSyncSelected(e.currentTarget.checked)} />
              <span>{t('usage.pricing.selectAll')}</span>
            </label>
            <button type="button" className="secondary-button compact-button" disabled={applyingSync || !syncDrafts.length} onClick={() => setAllSyncSelected(false)}>{t('usage.pricing.selectNone')}</button>
            <span className="usage-price-sync-selected">{t('usage.pricing.bulkSelected', { selected: selectedSyncCount, matched: syncDrafts.length })}</span>
          </div>
          <div className="usage-price-sync-list">
            {syncDrafts.map((item, i) => (
              <div className="usage-price-sync-row" key={item.price.model} data-selected={item.selected}>
                <label className="usage-price-sync-identity">
                  <Checkbox checked={item.selected} disabled={applyingSync} onChange={(e) => updateSyncDraft(i, { selected: e.currentTarget.checked })} />
                  <span><strong title={item.price.model}>{item.price.model}</strong><small>{item.price.sourceModelId}</small></span>
                </label>
                {(['prompt', 'completion', 'cacheRead', 'cacheCreation'] as const).map((field) => (
                  <label key={field} className="usage-price-sync-field">
                    <span>{t(`usage.pricing.${field}`)}</span>
                    <input type="number" min="0" step="any" value={item[field]} disabled={applyingSync} onChange={(e) => updateSyncDraft(i, { [field]: e.currentTarget.value })} />
                  </label>
                ))}
              </div>
            ))}
            {!syncDrafts.length ? <p>{t('usage.pricing.syncNoMatches')}</p> : null}
          </div>
          {syncPreview.unmatched.length > 0 ? (
            <details className="usage-price-sync-unmatched">
              <summary>{t('usage.pricing.syncUnmatched', { count: syncPreview.unmatched.length })}</summary>
              <p>{syncPreview.unmatched.join(', ')}</p>
            </details>
          ) : null}
          {syncError ? <Notice tone="error" variant="text">{syncError}</Notice> : null}
          <footer className="usage-price-sync-footer">
            <button type="button" className="secondary-button" disabled={applyingSync} onClick={() => setSyncPreview(null)}>{t('common.cancel')}</button>
            <button type="button" className="primary-button" disabled={applyingSync || !selectedSyncCount} onClick={() => void applySyncPrices()}>{applyingSync ? t('usage.pricing.saving') : t('usage.pricing.applySelected', { count: selectedSyncCount })}</button>
          </footer>
        </Dialog>
      ) : null}
    </section>
  );
}

function UsageEmpty() {
  const { t } = useI18n();
  return <EmptyState className="usage-empty" icon={<TriangleAlert size={18} />}>{t('usage.empty')}</EmptyState>;
}
