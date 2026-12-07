import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Database, RefreshCw, TriangleAlert } from 'lucide-react';
import {
  AGENT_USAGE_VIEWS, AgentUsageActivity, AgentUsageChart, agentSourceColor, agentUsageMoney as money,
  STRUCTURE_COLORS, type AgentUsageView as AgentUsageViewMode,
} from '../components/AgentUsageCharts';
import { AgentUsageRangePopover, type AgentUsageCustomRange } from '../components/AgentUsageRangePopover';
import { BrandIcon } from '../components/BrandIcon';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { SegmentedControl } from '../components/SegmentedControl';
import { useI18n } from '../i18n';
import {
  AGENT_USAGE_GRANULARITIES, AGENT_USAGE_GROUP_BY, AGENT_USAGE_TIME_RANGES, agentUsageHourAvailable,
  formatAgentUsageBucket, formatAgentUsageCompact, formatAgentUsageNumber, getAgentUsage, rangeGranularity, syncAgentUsage,
  type AgentUsageGranularity, type AgentUsageGroupBy, type AgentUsageMetric, type AgentUsageReport,
  type AgentUsageSource, type AgentUsageSpeedMetrics, type AgentUsageSyncProgress, type AgentUsageTimeRange,
} from '../services/agentUsage';
import {
  buildModelRanking, cacheHitRate, formatAgentTpsNumber, periodChange, resolveAgentTps, shareOf, sparklinePoints,
} from '../services/agentUsageCharts';
import { loadAgentUsageRefreshInterval, shouldSyncAgentUsageOnOpen } from '../services/agentUsagePreferences';
import { onAgentUsageSynced, onAgentUsageSyncProgress } from '../services/events';
import { formatCachedDate, formatCachedNumber } from '../services/intlCache';
import './AgentUsageView.css';

type RankingTab = 'models' | 'sources' | 'details';

const sourceLabels: Record<string, string> = {
  claude: 'Claude Code', codex: 'Codex', mcode: 'MCode', opencode: 'OpenCode', omp: 'Oh My Pi', pi: 'Pi',
  copilot: 'Copilot CLI', gemini: 'Gemini CLI', antigravity: 'Antigravity', kimi: 'Kimi', workbuddy: 'WorkBuddy',
  codebuddy: 'CodeBuddy', dsh: 'DeepSeek Harness', grokbuild: 'Grok Build', zcode: 'ZCode', stepcode: 'StepCode',
};
const MODEL_PREVIEW_COUNT = 8;
const PROGRESS_RELOAD_MS = 1200;
const TOKEN_KINDS = ['cacheRead', 'cacheCreation', 'input', 'output'] as const;
const PCT_0_OPTS: Intl.NumberFormatOptions = { style: 'percent', maximumFractionDigits: 0 };
const PCT_1_OPTS: Intl.NumberFormatOptions = { style: 'percent', maximumFractionDigits: 1 };
const SEC_1_OPTS: Intl.NumberFormatOptions = { minimumFractionDigits: 1, maximumFractionDigits: 1 };
const DATE_MED_OPTS: Intl.DateTimeFormatOptions = { dateStyle: 'medium' };
const DT_SHORT_OPTS: Intl.DateTimeFormatOptions = { dateStyle: 'short', timeStyle: 'short' };
const sourceLabel = (source: string) => sourceLabels[source] ?? source;

function Sparkline({ values, tone }: { values: number[]; tone: 'tokens' | 'cost' }) {
  const points = sparklinePoints(values, 100, 26);
  if (!points || values.every((v) => v <= 0)) return <span className="agent-usage-sparkline empty" aria-hidden="true" />;
  return (
    <svg className={`agent-usage-sparkline ${tone}`} viewBox="0 -2 100 30" preserveAspectRatio="none" aria-hidden="true">
      <polygon points={`0,28 ${points} 100,28`} /><polyline points={points} />
    </svg>
  );
}

export function AgentUsageView({ refreshKey, onLoadingChange }: { refreshKey: number; onLoadingChange: (loading: boolean) => void }) {
  const { t, locale } = useI18n();
  const [report, setReport] = useState<AgentUsageReport | null>(null);
  const [syncing, setSyncing] = useState(false);
  const [progress, setProgress] = useState<AgentUsageSyncProgress | null>(null);
  const [error, setError] = useState('');
  const [selectedSources, setSelectedSources] = useState<string[]>([]);
  const [timeRange, setTimeRange] = useState<AgentUsageTimeRange>('7d');
  const [customRange, setCustomRange] = useState<AgentUsageCustomRange | null>(null);
  const [rangeAnchor, setRangeAnchor] = useState<HTMLElement | null>(null);
  const [granularity, setGranularity] = useState<AgentUsageGranularity | ''>('');
  const [groupBy, setGroupBy] = useState<AgentUsageGroupBy>('source');
  const [metric, setMetric] = useState<AgentUsageMetric>('totalTokens');
  const [view, setView] = useState<AgentUsageViewMode>('trend');
  const [ranking, setRanking] = useState<RankingTab>('models');
  const [showAllModels, setShowAllModels] = useState(false);
  const mountedRef = useRef(false);
  const openedRef = useRef(false);
  const prevRefreshKeyRef = useRef(refreshKey);
  const filtersRef = useRef({ range: timeRange, sources: selectedSources, groupBy, granularity, ...(timeRange === 'custom' && customRange ? { start: customRange.start, end: customRange.end } : {}) });
  const reloadAtRef = useRef(0);
  const requestRef = useRef(0);
  const localSyncRef = useRef(false);
  filtersRef.current = { range: timeRange, sources: selectedSources, groupBy, granularity, ...(timeRange === 'custom' && customRange ? { start: customRange.start, end: customRange.end } : {}) };

  useEffect(() => { mountedRef.current = true; return () => { mountedRef.current = false; onLoadingChange(false); }; }, [onLoadingChange]);

  const loadReport = useCallback(async (): Promise<AgentUsageReport | null> => {
    const req = ++requestRef.current;
    try {
      const next = await getAgentUsage(filtersRef.current);
      if (!mountedRef.current || req !== requestRef.current) return null;
      setReport(next); setError('');
      const busy = next.syncing || localSyncRef.current;
      setSyncing(busy);
      if (!busy) setProgress(null);
      return next;
    } catch (reason) {
      if (mountedRef.current && req === requestRef.current) setError(String(reason) || t('usage.agentUsage.readFailed'));
      return null;
    }
  }, [t]);

  const finishSync = useCallback(() => { if (mountedRef.current) { setSyncing(false); setProgress(null); } }, []);

  const runSync = useCallback(async () => {
    if (mountedRef.current) setSyncing(true);
    localSyncRef.current = true;
    try {
      const res = await syncAgentUsage();
      localSyncRef.current = false;
      await loadReport();
      if (!res.skipped) finishSync();
    } catch (reason) {
      localSyncRef.current = false;
      if (mountedRef.current) setError(String(reason) || t('usage.agentUsage.readFailed'));
      finishSync();
    }
  }, [finishSync, loadReport, t]);

  useEffect(() => { onLoadingChange(syncing); }, [onLoadingChange, syncing]);

  useEffect(() => {
    const disposers: (() => void)[] = [];
    let disposed = false;
    const keep = (p: Promise<() => void>) => p.then((u) => { if (disposed) u(); else disposers.push(u); }).catch(() => {});
    keep(onAgentUsageSyncProgress((e) => {
      if (!mountedRef.current) return;
      setSyncing(true); setProgress(e.payload);
      const now = Date.now();
      if (e.payload.finished || now - reloadAtRef.current >= PROGRESS_RELOAD_MS) { reloadAtRef.current = now; void loadReport(); }
    }));
    keep(onAgentUsageSynced(() => { void loadReport().then(finishSync); }));
    return () => { disposed = true; disposers.forEach((d) => d()); };
  }, [finishSync, loadReport]);

  useEffect(() => {
    const manualRefresh = refreshKey !== prevRefreshKeyRef.current;
    prevRefreshKeyRef.current = refreshKey;
    void loadReport().then(() => {
      if (!mountedRef.current) return;
      const opening = !openedRef.current;
      openedRef.current = true;
      if (manualRefresh || (opening && shouldSyncAgentUsageOnOpen(loadAgentUsageRefreshInterval()))) void runSync();
    });
  }, [refreshKey, loadReport, runSync]);

  useEffect(() => { if (report) void loadReport(); }, [timeRange, customRange, selectedSources, groupBy, granularity]);

  const changeRange = (next: AgentUsageTimeRange, dates: AgentUsageCustomRange | null = null) => {
    setTimeRange(next); setCustomRange(dates);
    setGranularity(rangeGranularity(granularity || report?.bucket || '', agentUsageHourAvailable(next, dates?.start ?? '', new Date())));
  };
  const chooseRange = (next: AgentUsageTimeRange) => {
    if (next !== 'custom') { changeRange(next); return; }
    const anchor = document.querySelector<HTMLButtonElement>('.agent-usage-range [data-value="custom"]');
    anchor?.focus();
    setRangeAnchor((cur) => (cur ? null : anchor));
  };
  const closeRange = useCallback(() => setRangeAnchor(null), []);
  const toggleSource = (s: string) => setSelectedSources((cur) => (cur.includes(s) ? cur.filter((x) => x !== s) : [...cur, s]));

  const sources = report?.sources ?? [];
  const sourceOrder = useMemo(() => sources.map((s) => s.source), [sources]);
  const usedSources = useMemo(() => sources.filter((s) => s.totals.totalTokens > 0 || selectedSources.includes(s.source)).sort((a, b) => b.totals.totalTokens - a.totals.totalTokens), [selectedSources, sources]);
  const allSourceTokens = usedSources.reduce((s, x) => s + x.totals.totalTokens, 0);
  const models = useMemo(() => buildModelRanking(sources), [sources]);

  if (!report) {
    return error ? (
      <EmptyState className="agent-usage-loading" tone="error" icon={<TriangleAlert size={20} />} title={t('usage.agentUsage.title')}
        action={<button type="button" className="secondary-button" onClick={() => void loadReport().then(() => runSync())}>{t('usage.agentUsage.syncNow')}</button>}>
        {error}
      </EmptyState>
    ) : <EmptyState className="agent-usage-loading" icon={<Database size={22} />}>{t('usage.agentUsage.loading')}</EmptyState>;
  }

  const totals = report.totals;
  const percent = (value: number, digits: 0 | 1 = 1) => formatCachedNumber(locale, value, digits === 0 ? PCT_0_OPTS : PCT_1_OPTS);
  const changeText = (cur: number, prev: number | undefined) => {
    if (prev === undefined) return '';
    const c = periodChange(cur, prev);
    if (c === null) return t('usage.agentUsage.changeNoBaseline');
    return Math.abs(c) < 0.005 ? t('usage.agentUsage.changeFlat') : t(c > 0 ? 'usage.agentUsage.changeUp' : 'usage.agentUsage.changeDown', { percent: percent(Math.abs(c), 0) });
  };
  const changeTone = (cur: number, prev: number | undefined) => {
    const c = prev === undefined ? null : periodChange(cur, prev);
    return c === null || Math.abs(c) < 0.005 ? '' : c > 0 ? 'up' : 'down';
  };
  const lastSyncAt = report.lastSyncAt ? new Date(report.lastSyncAt) : null;
  const visibleModels = showAllModels ? models : models.slice(0, MODEL_PREVIEW_COUNT);
  const modelTotal = models.reduce((s, m) => s + m.totalTokens, 0);
  const detailRows = report.timeline.filter((r) => r.totalTokens > 0).reverse();
  const archivedLabel = (s: AgentUsageSource) => {
    const d = s.archivedAt ? new Date(s.archivedAt) : null;
    return !d || Number.isNaN(d.getTime()) ? t('usage.agentUsage.archivedUnknown') : t('usage.agentUsage.archived', { date: formatCachedDate(locale, d, DATE_MED_OPTS) });
  };
  const emptyText = syncing ? t('usage.agentUsage.building') : t('usage.agentUsage.empty');
  const hitRate = cacheHitRate(totals);
  const tokenParts = TOKEN_KINDS.map((kind, i) => ({
    kind, color: STRUCTURE_COLORS[i],
    value: kind === 'cacheRead' ? totals.cacheReadTokens : kind === 'cacheCreation' ? totals.cacheCreationTokens : kind === 'input' ? totals.inputTokens : totals.outputTokens,
  }));
  const tokenPartsTotal = tokenParts.reduce((s, p) => s + p.value, 0);
  const full = (v: number) => formatAgentUsageNumber(v, locale);
  const hourAvailable = agentUsageHourAvailable(timeRange, customRange?.start ?? '', new Date());
  const renderSpeedCell = (metrics: AgentUsageSpeedMetrics) => {
    const resolved = resolveAgentTps(metrics);
    if (!resolved) return <td className="speed empty">—</td>;
    const tokens = full(resolved.outputTokens);
    const seconds = formatCachedNumber(locale, resolved.durationMs / 1000, SEC_1_OPTS);
    const title = t(resolved.estimated ? 'usage.agentUsage.speedTitleEstimated' : 'usage.agentUsage.speedTitleExact', { tokens, seconds });
    return (
      <td className="speed" data-tps-kind={resolved.estimated ? 'estimated' : 'exact'} title={title}>
        {resolved.estimated ? <span className="agent-usage-tps-approx">≈ </span> : null}
        <span className="agent-usage-tps-value">{formatAgentTpsNumber(resolved.tps)}</span>
        <span className="agent-usage-tps-unit">{t('usage.agentUsage.tpsUnit')}</span>
      </td>
    );
  };
  const speedHeader = (
    <th className="speed" title={t('usage.agentUsage.speedHeaderHint')}>
      <span className="agent-usage-th-hint">{t('usage.agentUsage.column.speed')}</span>
    </th>
  );

  return (
    <section className="agent-usage-view" aria-label={t('usage.agentUsage.title')} aria-busy={syncing}>
      {error ? <Notice tone="error">{error}</Notice> : null}
      {rangeAnchor ? <AgentUsageRangePopover anchor={rangeAnchor} initial={customRange} onClose={closeRange} onApply={(dates) => { setRangeAnchor(null); changeRange('custom', dates); }} /> : null}
      <div className="agent-usage-toolbar">
        <div className="agent-usage-title-row">
          <h2>{t('usage.agentUsage.title')}</h2>
          <div aria-live="polite" className={`agent-usage-sync-status${syncing ? ' syncing' : ''}`}>
            <span className="agent-usage-sync-dot" aria-hidden="true" />
            {syncing ? (progress ? t('usage.agentUsage.syncProgress', { source: sourceLabel(progress.source), scanned: progress.scanned, total: progress.total }) : t('usage.agentUsage.syncing'))
              : lastSyncAt && !Number.isNaN(lastSyncAt.getTime()) ? <>{t('usage.agentUsage.lastSynced')} <time dateTime={report.lastSyncAt}>{formatCachedDate(locale, lastSyncAt, DT_SHORT_OPTS)}</time></>
              : t('usage.agentUsage.neverSynced')}
          </div>
        </div>
        <div className="agent-usage-toolbar-actions">
          <SegmentedControl className="usage-analysis-metric agent-usage-range" aria-label={t('usage.agentUsage.timeRange')} value={timeRange} onChange={chooseRange}
            items={AGENT_USAGE_TIME_RANGES.map((r) => (r === 'custom' && timeRange === 'custom' && customRange
              ? { value: r, label: customRange.preset ? t(`usage.agentUsage.preset.${customRange.preset}`) : `${customRange.start} ~ ${customRange.end}`, title: `${customRange.start} ~ ${customRange.end}` }
              : { value: r, label: t(`usage.agentUsage.range.${r}`) }))} />
          <SegmentedControl className="usage-analysis-metric agent-usage-granularity" aria-label={t('usage.agentUsage.granularity')} value={report.bucket}
            onChange={(next) => setGranularity(next as AgentUsageGranularity)}
            items={AGENT_USAGE_GRANULARITIES.map((item) => ({ value: item, label: t(`usage.agentUsage.granularity.${item}`), disabled: item === 'hour' && !hourAvailable, title: item === 'hour' && !hourAvailable ? t('usage.agentUsage.hourUnavailable') : undefined }))} />
          <button type="button" className="secondary-button compact-button agent-usage-sync" disabled={syncing} onClick={() => void runSync()}>
            <RefreshCw size={14} className={syncing ? 'agent-usage-spin' : ''} aria-hidden="true" />{t('usage.agentUsage.syncNow')}
          </button>
        </div>
      </div>

      {usedSources.length ? (
        <div className="agent-usage-chips" role="group" aria-label={t('usage.agentUsage.sourceFilter')}>
          <button type="button" className={`agent-usage-chip${selectedSources.length ? '' : ' selected'}`} aria-pressed={!selectedSources.length} onClick={() => setSelectedSources([])}>{t('usage.agentUsage.allSources')}</button>
          {usedSources.map((s) => {
            const sel = selectedSources.includes(s.source);
            return (
              <button type="button" key={s.source} className={`agent-usage-chip${sel ? ' selected' : ''}`} data-source={s.source} data-status={s.status} aria-pressed={sel} title={s.status === 'archived' ? archivedLabel(s) : undefined} onClick={() => toggleSource(s.source)}>
                <span className="agent-usage-chip-dot" style={{ background: agentSourceColor(s.source, sourceOrder) }} aria-hidden="true" />
                <BrandIcon name={s.source} size={14} /><span>{sourceLabel(s.source)}</span><small>{formatAgentUsageCompact(s.totals.totalTokens)}</small>
              </button>
            );
          })}
        </div>
      ) : null}

      <div className="agent-usage-kpis">
        <div className="surface-card agent-usage-kpi" data-kpi="tokens">
          <span>{t('usage.agentUsage.totalTokens')}</span>
          <strong title={full(totals.totalTokens)}>{formatAgentUsageCompact(totals.totalTokens)}</strong>
          <div className="agent-usage-kpi-trend">
            <small className={changeTone(totals.totalTokens, report.previous?.totalTokens)}>{changeText(totals.totalTokens, report.previous?.totalTokens) || t('usage.agentUsage.activeDays', { count: totals.days })}</small>
            <Sparkline values={report.timeline.map((r) => r.totalTokens)} tone="tokens" />
          </div>
          <div className="agent-usage-kpi-split">
            <span className="agent-usage-stack" aria-hidden="true">{tokenParts.map((p) => <span key={p.kind} style={{ width: `${shareOf(p.value, tokenPartsTotal) * 100}%`, background: p.color }} />)}</span>
            <span className="agent-usage-stack-legend">
              {tokenParts.filter((p) => p.value > 0).map((p) => (
                <span key={p.kind} title={full(p.value)}><i style={{ background: p.color }} aria-hidden="true" />{t(`usage.agentUsage.token.${p.kind}`)} {percent(shareOf(p.value, tokenPartsTotal), 0)}</span>
              ))}
            </span>
          </div>
        </div>
        <div className="surface-card agent-usage-kpi cost" data-kpi="cost">
          <span title={t('usage.agentUsage.costHint')}>{t('usage.agentUsage.estimatedCost')}</span>
          <strong>{money(totals.costUSD)}</strong>
          <div className="agent-usage-kpi-trend">
            <small className={changeTone(totals.costUSD, report.previous?.costUSD)}>{changeText(totals.costUSD, report.previous?.costUSD)}</small>
            <Sparkline values={report.timeline.map((r) => r.costUSD)} tone="cost" />
          </div>
          <small className="agent-usage-kpi-foot">
            {[t('usage.agentUsage.activeDays', { count: totals.days }), totals.days > 0 ? t('usage.agentUsage.dailyAverage', { value: money(totals.costUSD / totals.days) }) : ''].filter(Boolean).join(' · ')}
          </small>
        </div>
        <div className="surface-card agent-usage-kpi" data-kpi="cache">
          <span>{t('usage.agentUsage.cacheHitRate')}</span>
          <strong>{percent(hitRate)}</strong>
          <span className="agent-usage-meter" aria-hidden="true"><span style={{ width: `${hitRate * 100}%` }} /></span>
          <small className="agent-usage-kpi-foot">{t('usage.agentUsage.cacheHitDetail', { read: formatAgentUsageCompact(totals.cacheReadTokens), write: formatAgentUsageCompact(totals.cacheCreationTokens) })}</small>
        </div>
      </div>

      <section className="panel surface-card agent-usage-charts-panel">
        <div className="agent-usage-section-heading agent-usage-chart-heading">
          <SegmentedControl className="usage-analysis-metric agent-usage-view-tabs" aria-label={t('usage.agentUsage.viewLabel')} value={view} onChange={(v) => setView(v as AgentUsageViewMode)}
            items={AGENT_USAGE_VIEWS.map((item) => ({ value: item, label: t(`usage.agentUsage.view.${item}`) }))} />
          {view === 'trend' ? (
            <div className="agent-usage-chart-controls">
              <SegmentedControl className="usage-analysis-metric agent-usage-group-tabs" aria-label={t('usage.agentUsage.groupBy')} value={groupBy} onChange={(v) => setGroupBy(v as AgentUsageGroupBy)}
                items={AGENT_USAGE_GROUP_BY.map((item) => ({ value: item, label: t(`usage.agentUsage.groupBy.${item}`) }))} />
              <SegmentedControl className="usage-analysis-metric agent-usage-metric-tabs" aria-label={t('usage.agentUsage.metricLabel')} value={metric} onChange={(v) => setMetric(v as AgentUsageMetric)}
                items={[{ value: 'totalTokens', label: t('usage.agentUsage.metric.tokens') }, { value: 'costUSD', label: t('usage.agentUsage.metric.cost') }]} />
            </div>
          ) : null}
        </div>
        <AgentUsageChart view={view} metric={metric} report={report} groupBy={groupBy} locale={locale}
          seriesLabel={groupBy === 'source' || view !== 'trend' ? sourceLabel : (key) => key || t('usage.agentUsage.unknownModel')} />
      </section>

      <section className="panel surface-card agent-usage-activity">
        <div className="agent-usage-section-heading"><h3>{t('usage.agentUsage.activityTitle')}</h3><span>{t('usage.agentUsage.activityHint')}</span></div>
        <AgentUsageActivity report={report} locale={locale} />
      </section>

      <section className="panel surface-card agent-usage-ranking">
        <SegmentedControl className="agent-usage-ranking-tabs" aria-label={t('usage.agentUsage.rankingLabel')} value={ranking} onChange={(v) => setRanking(v as RankingTab)}
          items={[
            { value: 'models', label: <RankingTabLabel text={t('usage.agentUsage.tab.models')} count={models.length} /> },
            { value: 'sources', label: <RankingTabLabel text={t('usage.agentUsage.tab.sources')} count={usedSources.length} /> },
            { value: 'details', label: <RankingTabLabel text={t('usage.agentUsage.tab.details')} count={detailRows.length} /> },
          ]} />
        {ranking === 'models' ? (models.length ? (
          <>
            <div className="agent-usage-table-wrap">
              <table className="agent-usage-table" data-table="models">
                <thead><tr><th>{t('usage.agentUsage.models')}</th><th className="share">{t('usage.agentUsage.column.share')}</th><th>{t('usage.agentUsage.totalTokens')}</th>{speedHeader}<th>{t('usage.agentUsage.estimatedCost')}</th></tr></thead>
                <tbody>
                  {visibleModels.map((m) => {
                    const share = shareOf(m.totalTokens, modelTotal);
                    return (
                      <tr key={m.model} data-model={m.model}>
                        <td className="name" title={m.model || t('usage.agentUsage.unknownModel')}>{m.model || t('usage.agentUsage.unknownModel')}</td>
                        <td className="share"><ShareBar share={share} label={percent(share)} /></td>
                        <td title={full(m.totalTokens)}>{formatAgentUsageCompact(m.totalTokens)}</td>
                        {renderSpeedCell(m)}
                        <td className={m.priced ? undefined : 'unpriced'} title={m.priced ? undefined : t('usage.agentUsage.unpriced')}>{money(m.costUSD)}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            {models.length > MODEL_PREVIEW_COUNT ? <button type="button" className="link-button" onClick={() => setShowAllModels((c) => !c)}>{showAllModels ? t('usage.agentUsage.showFewerModels') : t('usage.agentUsage.showAllModels', { count: models.length })}</button> : null}
          </>
        ) : <EmptyState variant="compact">{emptyText}</EmptyState>) : null}
        {ranking === 'sources' ? (usedSources.length ? (
          <div className="agent-usage-table-wrap">
            <table className="agent-usage-table" data-table="sources">
              <thead><tr><th>{t('usage.agentUsage.sources')}</th><th className="share">{t('usage.agentUsage.column.share')}</th><th>{t('usage.agentUsage.totalTokens')}</th><th>{t('usage.agentUsage.column.days')}</th>{speedHeader}<th>{t('usage.agentUsage.estimatedCost')}</th></tr></thead>
              <tbody>
                {usedSources.map((s) => {
                  const share = shareOf(s.totals.totalTokens, allSourceTokens);
                  const dimmed = selectedSources.length > 0 && !selectedSources.includes(s.source);
                  return (
                    <tr key={s.source} data-source={s.source} className={dimmed ? 'dimmed' : undefined}>
                      <td className="name">
                        <span className="agent-usage-source-name">
                          <span className="agent-usage-chip-dot" style={{ background: agentSourceColor(s.source, sourceOrder) }} aria-hidden="true" />
                          <BrandIcon name={s.source} size={14} />{sourceLabel(s.source)}
                          {s.status === 'archived' ? <small>{archivedLabel(s)}</small> : null}
                        </span>
                      </td>
                      <td className="share"><ShareBar share={share} label={percent(share)} color={agentSourceColor(s.source, sourceOrder)} /></td>
                      <td title={full(s.totals.totalTokens)}>{formatAgentUsageCompact(s.totals.totalTokens)}</td>
                      <td>{s.totals.days}</td>
                      {renderSpeedCell(s.totals)}
                      <td>{money(s.totals.costUSD)}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        ) : <EmptyState variant="compact">{emptyText}</EmptyState>) : null}
        {ranking === 'details' ? (detailRows.length ? (
          <div className="agent-usage-table-wrap scroll" tabIndex={0} role="region" aria-label={t('usage.agentUsage.details')}>
            <table className="agent-usage-table" data-table="details">
              <thead><tr>
                <th>{t(`usage.agentUsage.bucketColumn.${report.bucket}`)}</th><th>{t('usage.agentUsage.inputTokens')}</th><th>{t('usage.agentUsage.outputTokens')}</th>
                <th>{t('usage.agentUsage.cacheReadTokens')}</th><th>{t('usage.agentUsage.cacheCreationTokens')}</th><th>{t('usage.agentUsage.totalTokens')}</th>{speedHeader}<th>{t('usage.agentUsage.estimatedCost')}</th>
              </tr></thead>
              <tbody>
                {detailRows.map((r) => (
                  <tr key={r.bucket}>
                    <td className="name">{formatAgentUsageBucket(r.bucket, report.bucket)}</td>
                    <td title={full(r.inputTokens)}>{formatAgentUsageCompact(r.inputTokens)}</td>
                    <td title={full(r.outputTokens)}>{formatAgentUsageCompact(r.outputTokens)}</td>
                    <td title={full(r.cacheReadTokens)}>{formatAgentUsageCompact(r.cacheReadTokens)}</td>
                    <td title={full(r.cacheCreationTokens)}>{formatAgentUsageCompact(r.cacheCreationTokens)}</td>
                    <td title={full(r.totalTokens)}><strong>{formatAgentUsageCompact(r.totalTokens)}</strong></td>
                    {renderSpeedCell(r)}
                    <td>{money(r.costUSD)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : <EmptyState variant="compact">{emptyText}</EmptyState>) : null}
      </section>
    </section>
  );
}

function RankingTabLabel({ text, count }: { text: string; count: number }) {
  return (
    <span className="agent-usage-tab-label">
      <span>{text}</span>
      <span className="agent-usage-tab-count">{count}</span>
    </span>
  );
}

function ShareBar({ share, label, color }: { share: number; label: string; color?: string }) {
  return (
    <span className="agent-usage-share">
      <span className="agent-usage-share-track" aria-hidden="true"><span style={{ width: `${Math.max(share > 0 ? 2 : 0, share * 100)}%`, background: color }} /></span>
      <span className="agent-usage-share-value">{label}</span>
    </span>
  );
}
