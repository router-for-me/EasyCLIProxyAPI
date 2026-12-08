import { useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type RefObject } from 'react';
import { useI18n } from '../i18n';
import {
  formatAgentUsageAxisLabel, formatAgentUsageBucket, formatAgentUsageCompact,
  type AgentUsageBucketRow, type AgentUsageMetric, type AgentUsageReport,
} from '../services/agentUsage';
import {
  axisGutter, axisScale, buildCalendarGrid, buildHourGrid, buildStackedSeries, buildTokenStructure,
  calendarMinColumns, calendarMonthStarts, calendarSpanDays, heatLevel, heatThresholds, labelStep, peakValue, slotIndexAt,
} from '../services/agentUsageCharts';
import { formatCachedNumber, getDateTimeFormat } from '../services/intlCache';
import { EmptyState } from './EmptyState';
import './AgentUsageCharts.css';

export const AGENT_USAGE_VIEWS = ['trend', 'structure'] as const;
export type AgentUsageView = (typeof AGENT_USAGE_VIEWS)[number];
export const STRUCTURE_COLORS = ['#10b981', '#a7f3d0', '#3b82f6', '#f59e0b'];

const SERIES_COLORS = ['#3b82f6', '#10b981', '#f59e0b', '#8b5cf6', '#ec4899', '#06b6d4', '#94a3b8'];
const SOURCE_COLORS = ['#3b82f6', '#10b981', '#8b5cf6', '#0ea5e9', '#ec4899', '#f59e0b', '#14b8a6', '#6366f1', '#ef4444', '#84cc16', '#f97316', '#06b6d4', '#22c55e', '#d946ef', '#a855f7'];
const OTHER_COLOR = '#94a3b8';
const [BAR_TOP, BAR_LEFT, AXIS_LABEL_GAP, TOOLTIP_WIDTH, SPARSE_BARS] = [16, 44, 8, 220, 16];
const [HEAT_CELL, HEAT_GAP, HEAT_LEFT, HEAT_TOP, CALENDAR_TAIL, YEAR_LABEL_WIDTH] = [13, 3, 30, 18, 24, 72];
const HEAT_PITCH = HEAT_CELL + HEAT_GAP;

const USD_2_OPTS: Intl.NumberFormatOptions = { style: 'currency', currency: 'USD', minimumFractionDigits: 2, maximumFractionDigits: 2 };
const USD_4_OPTS: Intl.NumberFormatOptions = { style: 'currency', currency: 'USD', minimumFractionDigits: 4, maximumFractionDigits: 4 };
const WEEKDAY_OPTS: Intl.DateTimeFormatOptions = { weekday: 'short', timeZone: 'UTC' };
const MONTH_UTC_OPTS: Intl.DateTimeFormatOptions = { month: 'short', timeZone: 'UTC' };
const YEAR_MONTH_UTC_OPTS: Intl.DateTimeFormatOptions = { year: 'numeric', month: 'short', timeZone: 'UTC' };

export function agentSourceColor(source: string, sources: string[]): string {
  const idx = sources.indexOf(source);
  return idx >= 0 ? SOURCE_COLORS[idx % SOURCE_COLORS.length] : OTHER_COLOR;
}

export const agentUsageMoney = (value: number): string =>
  formatCachedNumber('en-US', value, value >= 1 || value === 0 ? USD_2_OPTS : USD_4_OPTS);

const valueText = (value: number, metric: AgentUsageMetric): string =>
  metric === 'costUSD' ? agentUsageMoney(value) : formatAgentUsageCompact(value);

type Segment = { key: string; value: number; color: string; label: string };
type Bar = { bucket: string; segments: Segment[] };
type Tip = { x: number; y: number; title: string; total: string; rows: { label: string; value: string; color?: string }[]; extra?: string; above?: boolean };

function useWidth(ref: RefObject<HTMLDivElement | null>): number {
  const [width, setWidth] = useState(720);
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node) return;
    const measure = () => setWidth(Math.max(240, Math.round(node.getBoundingClientRect().width)));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(node);
    return () => ro.disconnect();
  }, [ref]);
  return width;
}

export function AgentUsageChart({ view, metric, report, groupBy, seriesLabel }: {
  view: AgentUsageView; metric: AgentUsageMetric; report: AgentUsageReport;
  groupBy: 'source' | 'model'; locale: string; seriesLabel: (key: string) => string;
}) {
  const { t } = useI18n();
  const plotRef = useRef<HTMLDivElement>(null);
  const width = useWidth(plotRef);
  const label = (key: string) => (key === '__other__' ? t('usage.agentUsage.chart.other') : seriesLabel(key));
  const buckets = useMemo(() => report.timeline.map((r) => r.bucket), [report.timeline]);
  const sourceOrder = useMemo(() => report.sources.map((s) => s.source), [report.sources]);

  const stack = useMemo(() => {
    if (groupBy === 'source') {
      return buildStackedSeries(report.sources.filter((s) => s.series.length > 0).map((s) => ({ key: s.source, label: s.source, rows: s.series })), metric, buckets);
    }
    const byModel = new Map<string, AgentUsageBucketRow[]>();
    report.sources.forEach((s) => s.series.forEach((row) => {
      const sep = row.bucket.indexOf('|');
      const bucket = sep >= 0 ? row.bucket.slice(0, sep) : row.bucket;
      const model = sep >= 0 ? row.bucket.slice(sep + 1) : s.source;
      const rows = byModel.get(model) ?? [];
      rows.push({ ...row, bucket });
      byModel.set(model, rows);
    }));
    return buildStackedSeries([...byModel].map(([model, rows]) => ({ key: model, label: model, rows })), metric, buckets);
  }, [buckets, groupBy, metric, report.sources]);

  let content;
  if (report.totals.totalTokens <= 0) {
    content = <EmptyState variant="compact">{t('usage.agentUsage.chart.empty')}</EmptyState>;
  } else if (view === 'trend') {
    const seriesColor = (key: string) => (groupBy === 'source'
      ? agentSourceColor(key, sourceOrder)
      : key === '__other__' ? OTHER_COLOR : SERIES_COLORS[stack.keys.indexOf(key) % SERIES_COLORS.length]);
    const bars: Bar[] = stack.points.map((p) => ({
      bucket: p.bucket,
      segments: p.segments.map((seg) => ({ key: seg.key, value: seg.value, color: seriesColor(seg.key), label: label(seg.key) })),
    }));
    content = <>
      <BarChart bars={bars} max={stack.max} metric={metric} kind={report.bucket} width={width} label={t('usage.agentUsage.view.trend')} />
      <ChartLegend keys={stack.keys} label={label} color={seriesColor} />
    </>;
  } else {
    const kinds = ['cacheRead', 'cacheCreation', 'input', 'output'] as const;
    const rows = buildTokenStructure(report.timeline);
    const bars: Bar[] = rows.map((r) => ({
      bucket: r.bucket,
      segments: kinds.map((k, i) => ({ key: k, value: r[k], color: STRUCTURE_COLORS[i], label: t(`usage.agentUsage.token.${k}`) })),
    }));
    content = <>
      <BarChart bars={bars} max={peakValue(rows.map((r) => r.input + r.output + r.cacheRead + r.cacheCreation))} metric="totalTokens" kind={report.bucket} width={width} label={t('usage.agentUsage.view.structure')} />
      <ChartLegend keys={[...kinds]} label={(k) => t(`usage.agentUsage.token.${k as (typeof kinds)[number]}`)} color={(k) => STRUCTURE_COLORS[kinds.indexOf(k as (typeof kinds)[number])]} />
    </>;
  }
  return <div className="agent-usage-chart" ref={plotRef} data-view={view}>{content}</div>;
}

function BarChart({ bars, max, metric, kind, width, label }: {
  bars: Bar[]; max: number; metric: AgentUsageMetric; kind: AgentUsageReport['bucket']; width: number; label: string;
}) {
  const [active, setActive] = useState<number | null>(null);
  const height = Math.round(Math.max(220, Math.min(320, width * 0.2)));
  const baseline = height - 24;
  const sparse = bars.length <= SPARSE_BARS;
  const { ceiling, step } = axisScale(max);
  const right = width - 4;
  const ticks = Array.from({ length: Math.round(ceiling / step) + 1 }, (_, i) => i * step);
  const left = axisGutter(ticks.map((t) => valueText(t, metric)), BAR_LEFT, AXIS_LABEL_GAP);
  const plotWidth = right - left;
  const slot = plotWidth / Math.max(1, bars.length);
  const barWidth = Math.max(1, Math.min(sparse ? 64 : 32, slot * (slot > 6 ? 0.62 : 0.9)));
  const every = labelStep(bars.length, plotWidth, kind === 'hour' ? 96 : 64);
  const scale = (v: number) => (ceiling > 0 ? (v / ceiling) * (baseline - BAR_TOP) : 0);
  const activeBar = active === null ? null : bars[active];
  const tip: Tip | null = activeBar && active !== null ? {
    x: left + (active + 0.5) * slot, y: 0, title: formatAgentUsageBucket(activeBar.bucket, kind),
    total: valueText(activeBar.segments.reduce((s, seg) => s + seg.value, 0), metric),
    rows: activeBar.segments.filter((s) => s.value > 0).reverse().map((s) => ({ label: s.label, value: valueText(s.value, metric), color: s.color })),
  } : null;

  const move = (e: PointerEvent<SVGSVGElement>) => {
    const b = e.currentTarget.getBoundingClientRect();
    setActive(slotIndexAt(((e.clientX - b.left) / b.width) * width, left, plotWidth, bars.length));
  };
  const keyDown = (e: KeyboardEvent<SVGSVGElement>) => {
    const last = bars.length - 1;
    const next = e.key === 'ArrowRight' ? Math.min(last, active === null ? 0 : active + 1)
      : e.key === 'ArrowLeft' ? Math.max(0, active === null ? last : active - 1)
      : e.key === 'Home' ? 0 : e.key === 'End' ? last : undefined;
    if (e.key === 'Escape') setActive(null);
    if (next !== undefined) { e.preventDefault(); setActive(next); }
  };

  return (
    <div className="agent-usage-plot" style={{ height }}>
      <svg className="agent-usage-svg" viewBox={`0 0 ${width} ${height}`} width={width} height={height} role="img" aria-label={label}
        tabIndex={bars.length ? 0 : undefined} onPointerMove={move} onPointerLeave={() => setActive(null)} onBlur={() => setActive(null)} onKeyDown={keyDown}>
        {ticks.map((tick) => {
          const y = baseline - scale(tick);
          return <g key={tick} className={`agent-usage-axis${tick === 0 ? ' baseline' : ''}`}><line x1={left} x2={right} y1={y} y2={y} /><text x={left - AXIS_LABEL_GAP} y={y + 3} textAnchor="end">{valueText(tick, metric)}</text></g>;
        })}
        {active !== null ? <rect className="agent-usage-highlight" x={left + active * slot} y={BAR_TOP - 4} width={slot} height={baseline - BAR_TOP + 4} rx="3" /> : null}
        {bars.map((bar, i) => {
          let cursor = 0;
          const x = left + i * slot + (slot - barWidth) / 2;
          const visible = bar.segments.filter((s) => s.value > 0);
          return (
            <g key={bar.bucket} className="agent-usage-bar" data-bucket={bar.bucket}>
              {visible.map((seg, si) => {
                const h = scale(seg.value);
                const y = baseline - cursor - h;
                cursor += h;
                return <rect key={seg.key} x={x} y={y} width={barWidth} height={Math.max(0.5, h)} fill={seg.color} rx={si === visible.length - 1 && barWidth > 4 ? Math.min(3, barWidth / 3) : 0} />;
              })}
              {sparse && cursor > 0 ? <text className="agent-usage-bar-value" x={x + barWidth / 2} y={baseline - cursor - 6} textAnchor="middle">{valueText(bar.segments.reduce((s, seg) => s + seg.value, 0), metric)}</text> : null}
              {i % every === 0 ? <text className="agent-usage-axis-label" x={left + (i + 0.5) * slot} y={height - 6} textAnchor="middle">{formatAgentUsageAxisLabel(bar.bucket, kind, bars[i - every]?.bucket)}</text> : null}
            </g>
          );
        })}
      </svg>
      {tip ? <ChartTooltip tip={tip} width={width} /> : null}
    </div>
  );
}

const localDay = (d: Date): string => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;

export function AgentUsageActivity({ report, locale }: { report: AgentUsageReport; locale: string }) {
  const { t } = useI18n();
  const weekdays = useMemo(() => {
    const fmt = getDateTimeFormat(locale, WEEKDAY_OPTS);
    return Array.from({ length: 7 }, (_, i) => fmt.format(new Date(Date.UTC(2024, 0, 1) + i * 86_400_000)));
  }, [locale]);
  const today = localDay(new Date());
  const calendarMinWidth = HEAT_LEFT + calendarMinColumns(report.calendar[0]?.date ?? today, today) * HEAT_PITCH + CALENDAR_TAIL;
  return (
    <div className="agent-usage-activity-grid">
      <div className="agent-usage-activity-block" data-view="calendar" style={{ flexBasis: calendarMinWidth }}>
        <div className="agent-usage-activity-heading"><h4>{t('usage.agentUsage.view.calendar')}</h4><span>{t('usage.agentUsage.calendarHint')}</span></div>
        <CalendarHeatmap report={report} weekdays={weekdays} locale={locale} label={t('usage.agentUsage.view.calendar')} />
      </div>
      <div className="agent-usage-activity-block" data-view="hours">
        <div className="agent-usage-activity-heading"><h4>{t('usage.agentUsage.view.hours')}</h4><span>{t('usage.agentUsage.hoursWindow')}</span></div>
        <HoursHeatmap report={report} weekdays={weekdays} label={t('usage.agentUsage.view.hours')} />
      </div>
      <div className="agent-usage-heat-legend" aria-hidden="true">
        <span>{t('usage.agentUsage.heatLess')}</span>
        {[0, 1, 2, 3, 4].map((l) => <i key={l} className={`agent-usage-heat level-${l}`} />)}
        <span>{t('usage.agentUsage.heatMore')}</span>
      </div>
    </div>
  );
}

function CalendarHeatmap({ report, weekdays, locale, label }: { report: AgentUsageReport; weekdays: string[]; locale: string; label: string }) {
  const [tip, setTip] = useState<Tip | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const available = useWidth(scrollRef);
  const end = localDay(new Date());
  const grid = buildCalendarGrid(report.calendar, end, calendarSpanDays(report.calendar[0]?.date ?? end, end, Math.floor((available - CALENDAR_TAIL) / HEAT_PITCH)));
  const thresholds = heatThresholds(report.calendar.map((r) => r.totalTokens));
  const costs = new Map(report.calendar.map((r) => [r.date, r.costUSD]));
  const width = grid.length * HEAT_PITCH + CALENDAR_TAIL;
  const height = HEAT_TOP + 7 * HEAT_PITCH;
  const monthFmt = getDateTimeFormat(locale, MONTH_UTC_OPTS);
  const yearMonthFmt = getDateTimeFormat(locale, YEAR_MONTH_UTC_OPTS);
  const monthStarts = calendarMonthStarts(grid, end);

  useLayoutEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    const pin = () => { node.scrollLeft = node.scrollWidth; };
    pin();
    const ro = new ResizeObserver(pin);
    ro.observe(node);
    return () => ro.disconnect();
  }, [grid.length]);

  return (
    <div className="agent-usage-calendar">
      <svg className="agent-usage-svg" viewBox={`0 0 ${HEAT_LEFT} ${height}`} width={HEAT_LEFT} height={height} aria-hidden="true">
        {[0, 2, 4, 6].map((i) => <text key={i} className="agent-usage-axis-label" x={HEAT_LEFT - 6} y={HEAT_TOP + i * HEAT_PITCH + HEAT_CELL - 3} textAnchor="end">{weekdays[i]}</text>)}
      </svg>
      <div className="agent-usage-plot agent-usage-scroll" ref={scrollRef} onPointerLeave={() => setTip(null)}>
        <svg className="agent-usage-svg" viewBox={`0 0 ${width} ${height}`} width={width} height={height} role="img" aria-label={label}>
          {grid.map((week, wi) => {
            const x = wi * HEAT_PITCH;
            const monthStart = monthStarts[wi];
            const yearLabel = monthStart?.slice(5, 7) === '01';
            return (
              <g key={week[0].date}>
                {monthStart ? (
                  <text className="agent-usage-axis-label" x={yearLabel && x + YEAR_LABEL_WIDTH > width ? width : x} y={11} textAnchor={yearLabel && x + YEAR_LABEL_WIDTH > width ? 'end' : undefined}>
                    {(yearLabel ? yearMonthFmt : monthFmt).format(new Date(`${monthStart}T00:00:00Z`))}
                  </text>
                ) : null}
                {week.map((day, di) => {
                  if (day.date > end) return null;
                  const y = HEAT_TOP + di * HEAT_PITCH;
                  return (
                    <rect key={day.date} className={`agent-usage-heat level-${heatLevel(day.value, thresholds)}`} data-date={day.date} x={x} y={y} width={HEAT_CELL} height={HEAT_CELL} rx="3"
                      onPointerEnter={() => setTip({ x: x + HEAT_CELL / 2, y: di > 2 ? y - 6 : y + HEAT_CELL + 6, above: di > 2, title: day.date, total: formatAgentUsageCompact(day.value), rows: [], extra: day.value > 0 ? agentUsageMoney(costs.get(day.date) ?? 0) : undefined })} />
                  );
                })}
              </g>
            );
          })}
        </svg>
        {tip ? <ChartTooltip tip={tip} width={width} compact /> : null}
      </div>
    </div>
  );
}

function HoursHeatmap({ report, weekdays, label }: { report: AgentUsageReport; weekdays: string[]; label: string }) {
  const [tip, setTip] = useState<Tip | null>(null);
  const grid = buildHourGrid(report.hourly);
  const thresholds = heatThresholds(grid.flat());
  const width = HEAT_LEFT + 24 * HEAT_PITCH;
  const height = HEAT_TOP + 7 * HEAT_PITCH;
  return (
    <div className="agent-usage-plot" onPointerLeave={() => setTip(null)}>
      <svg className="agent-usage-svg" viewBox={`0 0 ${width} ${height}`} width={width} height={height} role="img" aria-label={label}>
        {[0, 6, 12, 18].map((h) => <text key={h} className="agent-usage-axis-label" x={HEAT_LEFT + h * HEAT_PITCH} y={11}>{h}</text>)}
        {grid.map((row, wd) => row.map((v, h) => {
          const [x, y] = [HEAT_LEFT + h * HEAT_PITCH, HEAT_TOP + wd * HEAT_PITCH];
          return (
            <rect key={`${wd}-${h}`} className={`agent-usage-heat level-${heatLevel(v, thresholds)}`} x={x} y={y} width={HEAT_CELL} height={HEAT_CELL} rx="3"
              onPointerEnter={() => setTip({ x: x + HEAT_CELL / 2, y: wd > 2 ? y - 6 : y + HEAT_CELL + 6, above: wd > 2, title: `${weekdays[wd]} ${String(h).padStart(2, '0')}:00`, total: formatAgentUsageCompact(v), rows: [] })} />
          );
        }))}
        {[0, 2, 4, 6].map((i) => <text key={i} className="agent-usage-axis-label" x={HEAT_LEFT - 6} y={HEAT_TOP + i * HEAT_PITCH + HEAT_CELL - 3} textAnchor="end">{weekdays[i]}</text>)}
      </svg>
      {tip ? <ChartTooltip tip={tip} width={width} compact /> : null}
    </div>
  );
}

function ChartTooltip({ tip, width, compact = false }: { tip: Tip; width: number; compact?: boolean }) {
  const boxWidth = Math.min(compact ? 160 : TOOLTIP_WIDTH, width);
  return (
    <div className={`agent-usage-tooltip${compact ? ' compact' : ''}${tip.above ? ' above' : ''}`} data-theme-surface="overlay" aria-hidden="true"
      style={{ left: Math.max(0, Math.min(width - boxWidth, tip.x - boxWidth / 2)), top: tip.y, width: boxWidth }}>
      <div className="agent-usage-tooltip-head"><strong>{tip.title}</strong><b>{tip.total}</b></div>
      {tip.extra ? <div className="agent-usage-tooltip-row"><span /><b>{tip.extra}</b></div> : null}
      {tip.rows.map((r) => (
        <div key={r.label} className="agent-usage-tooltip-row">
          <span>{r.color ? <i style={{ background: r.color }} /> : null}{r.label}</span><b>{r.value}</b>
        </div>
      ))}
    </div>
  );
}

function ChartLegend({ keys, label, color }: { keys: string[]; label: (key: string) => string; color: (key: string) => string }) {
  return (
    <ul className="agent-usage-chart-legend">
      {keys.map((k) => <li key={k}><span className="agent-usage-chart-swatch" style={{ background: color(k) }} aria-hidden="true" /><span className="agent-usage-chart-legend-label">{label(k)}</span></li>)}
    </ul>
  );
}
