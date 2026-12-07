import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import {
  ArrowDown, ArrowUp, Brain, ChevronDown, ChevronLeft, ChevronRight, ChevronUp, Columns3, Copy,
  Database, DatabaseZap, Download, RotateCcw, Search, TriangleAlert, X,
} from 'lucide-react';
import { FloatingNotice, useAppNotice } from '../appNotice';
import { Button, IconButton } from '../components/Button';
import { Checkbox } from '../components/Checkbox';
import { Dialog } from '../components/Dialog';
import { EmptyState } from '../components/EmptyState';
import { SearchInput } from '../components/SearchInput';
import { Select } from '../components/Select';
import { Switch } from '../components/Switch';
import { getCurrentLocale, useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { usePrivacyMask } from '../privacy';
import { copyTextToClipboard } from '../services/clipboard';
import { formatCachedDate, formatCachedNumber } from '../services/intlCache';
import { save, useRuntimeCapabilities } from '../services/platform';
import { getUsageEvents, saveUsageEventsExport, type UsageEventPage, type UsageEventQuery, type UsageRecord } from '../services/usage';
import { formatCacheReadRate, formatGenerationSpeed, getSpeedMode, setSpeedMode, type GenerationSpeedMode } from '../services/usageMetrics';
import { usageModelDetails } from '../services/usageModel';
import { formatDuration, formatUsageNumber } from '../services/usageNumber';
import { usagePreferences } from '../services/usagePreferences';
import { usageProviderDetails } from '../services/usageProvider';

export type { UsageEventPage, UsageRecord } from '../services/usage';

const TIME_OPTS: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false };
const DATE_OPTS: Intl.DateTimeFormatOptions = { year: 'numeric', month: '2-digit', day: '2-digit' };
const COST_OPTS: Intl.NumberFormatOptions = {
  style: 'currency', currency: 'USD', currencyDisplay: 'narrowSymbol', minimumFractionDigits: 2, maximumFractionDigits: 6,
};
const INT_OPTS: Intl.NumberFormatOptions = {};
const VIRTUAL_THRESHOLD = 60;
const ESTIMATED_ROW_HEIGHT = 56;
const VIRTUAL_OVERSCAN = 12;

const compactNumber = (value: number) => formatUsageNumber(value, getCurrentLocale());
const compactDuration = (value: number) => formatDuration(value, getCurrentLocale());
const formatExactNumber = (value: number) => formatCachedNumber(getCurrentLocale(), value, INT_OPTS);
const formatUsdCost = (value: number) => formatCachedNumber(getCurrentLocale(), value, COST_OPTS);

const durationTone = (value: number | null | undefined) =>
  value == null || !Number.isFinite(value) || value < 0 ? undefined : value >= 30_000 ? 'tone-bad' : value >= 15_000 ? 'tone-warn' : 'tone-good';

const formatTime = (value: string) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : formatCachedDate(getCurrentLocale(), date, TIME_OPTS);
};
const formatEventDate = (value: string) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? '' : formatCachedDate(getCurrentLocale(), date, DATE_OPTS);
};

type EventColumnKey = 'time' | 'model' | 'provider' | 'source' | 'key' | 'cache' | 'cost' | 'total' | 'result' | 'latency' | 'speed' | 'request';
type EventColumnDef = { key: EventColumnKey; labelKey: MessageKey; defaultWidth: number; minWidth: number; align: 'left' | 'center' | 'right' };

const EVENT_COLUMNS: readonly EventColumnDef[] = [
  { key: 'time', labelKey: 'usage.column.time', defaultWidth: 104, minWidth: 84, align: 'left' },
  { key: 'model', labelKey: 'usage.column.model', defaultWidth: 146, minWidth: 112, align: 'left' },
  { key: 'source', labelKey: 'usage.column.source', defaultWidth: 104, minWidth: 92, align: 'left' },
  { key: 'key', labelKey: 'usage.column.key', defaultWidth: 132, minWidth: 100, align: 'left' },
  { key: 'provider', labelKey: 'usage.column.provider', defaultWidth: 92, minWidth: 84, align: 'left' },
  { key: 'result', labelKey: 'usage.column.result', defaultWidth: 116, minWidth: 80, align: 'left' },
  { key: 'total', labelKey: 'usage.column.tokens', defaultWidth: 108, minWidth: 96, align: 'left' },
  { key: 'cache', labelKey: 'usage.column.cache', defaultWidth: 86, minWidth: 80, align: 'left' },
  { key: 'latency', labelKey: 'usage.column.latency', defaultWidth: 114, minWidth: 100, align: 'center' },
  { key: 'speed', labelKey: 'usage.column.speed', defaultWidth: 86, minWidth: 72, align: 'left' },
  { key: 'cost', labelKey: 'usage.column.cost', defaultWidth: 92, minWidth: 84, align: 'left' },
  { key: 'request', labelKey: 'usage.column.request', defaultWidth: 128, minWidth: 88, align: 'left' },
] as const;

const DEFAULT_EVENT_VISIBLE_COLUMNS: readonly EventColumnKey[] = ['time', 'model', 'source', 'key', 'result', 'total', 'cache', 'latency', 'speed', 'cost'];
const EVENT_COL_WIDTHS_STORAGE_KEY = 'cpa-gui.usage-events-col-widths.v4';
const EVENT_VISIBLE_COLS_STORAGE_KEY = 'cpa-gui.usage-events-visible-cols.v6';
const EVENT_COLLAPSE_ERRORS_KEY = 'cpa-gui.usage-events-collapse-errors.v1';
const getAllEventColumnKeys = () => EVENT_COLUMNS.map((c) => c.key);

const firstStored = (keys: readonly string[]) => {
  for (const k of keys) { const v = usagePreferences.getItem(k); if (v != null) return v; }
  return null;
};

export const getInitialVisibleColumns = (): EventColumnKey[] => {
  try {
    const raw = firstStored([EVENT_VISIBLE_COLS_STORAGE_KEY, 'cpa-gui.usage-events-visible-cols.v5', 'cpa-gui.usage-events-visible-cols.v4', 'cpa-gui.usage-events-visible-cols.v3', 'cpa-gui.usage-events-visible-cols.v2']);
    const parsed: unknown = raw ? JSON.parse(raw) : null;
    if (Array.isArray(parsed)) {
      const known = new Set<EventColumnKey>(getAllEventColumnKeys());
      const seen = new Set<EventColumnKey>();
      const saved = parsed.filter((k): k is EventColumnKey => typeof k === 'string' && known.has(k as EventColumnKey) && !seen.has(k as EventColumnKey) && Boolean(seen.add(k as EventColumnKey)));
      if (saved.length > 0) return saved;
    }
  } catch {}
  return [...DEFAULT_EVENT_VISIBLE_COLUMNS];
};

export const getInitialCollapseErrors = (): boolean => {
  try {
    const raw = usagePreferences.getItem(EVENT_COLLAPSE_ERRORS_KEY);
    if (raw === '0' || raw === 'false') return false;
  } catch {}
  return true;
};

export const getInitialColumnWidths = (): Record<EventColumnKey, number> => {
  const initial = Object.fromEntries(EVENT_COLUMNS.map((c) => [c.key, c.defaultWidth])) as Record<EventColumnKey, number>;
  try {
    const raw = firstStored([EVENT_COL_WIDTHS_STORAGE_KEY, 'cpa-gui.usage-events-col-widths.v3', 'cpa-gui.usage-events-col-widths.v2', 'cpa-gui.usage-events-col-widths.v1']);
    const parsed = raw ? JSON.parse(raw) : null;
    if (parsed && typeof parsed === 'object') {
      for (const col of EVENT_COLUMNS) {
        if (typeof parsed[col.key] === 'number' && Number.isFinite(parsed[col.key]) && parsed[col.key] >= col.minWidth) {
          initial[col.key] = Math.min(800, Math.round(parsed[col.key]));
        }
      }
    }
  } catch {}
  return initial;
};

const usageEventsExportName = (d = new Date()) =>
  `usage-events-${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}.csv`;

function usageEventsCsv(records: UsageRecord[]) {
  const headers = ['id', 'row_id', 'timestamp', 'api_key_display', 'api_key_remark', 'api_key_hash', 'source', 'source_display', 'provider', 'model', 'alias', 'response_model', 'reasoning_effort', 'endpoint', 'failed', 'canceled', 'failure_status', 'failure_body', 'latency_ms', 'ttft_ms', 'input_tokens', 'output_tokens', 'reasoning_tokens', 'cache_read_tokens', 'cache_creation_tokens', 'total_tokens', 'estimated_cost_usd', 'pricing_model'];
  const csvCell = (value: string | number | boolean | null) => {
    const text = value == null ? '' : String(value);
    const safe = typeof value === 'string' && /^[\s\u0000-\u001f]*[=+@-]/.test(text) ? `'${text}` : text;
    return `"${safe.replace(/"/g, '""')}"`;
  };
  const rows = records.map((r) => [r.id, r.row_id, r.timestamp, r.api_key_display, r.api_key_remark, r.api_key_hash, r.source, r.source_display, r.provider, r.model, r.alias, r.response_model ?? '', r.reasoning_effort, r.endpoint, r.failed, r.canceled, r.failure_status, r.failure_body, r.latency_ms, r.ttft_ms, r.tokens.input_tokens, r.tokens.output_tokens, r.tokens.reasoning_tokens, r.tokens.cache_read_tokens, r.tokens.cache_creation_tokens, r.tokens.total_tokens, r.cost?.total ?? null, r.cost?.pricing_model ?? '']);
  return `\uFEFF${[headers, ...rows].map((row) => row.map(csvCell).join(',')).join('\r\n')}`;
}

function TableTopScrollbar({ tableWrapRef }: { tableWrapRef: React.RefObject<HTMLDivElement | null> }) {
  const scrollbarRef = useRef<HTMLDivElement | null>(null);
  const trackRef = useRef<HTMLTableElement | null>(null);

  useEffect(() => {
    const [scrollbar, track, tableWrap] = [scrollbarRef.current, trackRef.current, tableWrapRef.current];
    if (!scrollbar || !track || !tableWrap) return;
    let [lastScrollbarLeft, lastTableLeft] = [scrollbar.scrollLeft, tableWrap.scrollLeft];
    const syncTable = () => {
      if (scrollbar.scrollLeft === lastScrollbarLeft) return;
      lastScrollbarLeft = scrollbar.scrollLeft;
      tableWrap.scrollLeft = lastScrollbarLeft;
      lastTableLeft = tableWrap.scrollLeft;
    };
    const syncScrollbar = () => {
      if (tableWrap.scrollLeft === lastTableLeft) return;
      lastTableLeft = tableWrap.scrollLeft;
      scrollbar.scrollLeft = lastTableLeft;
      lastScrollbarLeft = scrollbar.scrollLeft;
    };
    const updateLayout = () => {
      const maxScroll = Math.max(0, tableWrap.scrollWidth - tableWrap.clientWidth);
      const left = Math.min(tableWrap.scrollLeft, maxScroll);
      track.style.width = `${scrollbar.clientWidth + maxScroll}px`;
      scrollbar.classList.toggle('is-hidden', maxScroll <= 0);
      tableWrap.scrollLeft = left;
      scrollbar.scrollLeft = left;
      lastTableLeft = tableWrap.scrollLeft;
      lastScrollbarLeft = scrollbar.scrollLeft;
    };
    updateLayout();
    scrollbar.addEventListener('scroll', syncTable, { passive: true });
    tableWrap.addEventListener('scroll', syncScrollbar, { passive: true });
    const ro = new ResizeObserver(updateLayout);
    ro.observe(tableWrap);
    ro.observe(scrollbar);
    if (tableWrap.firstElementChild) ro.observe(tableWrap.firstElementChild);
    return () => {
      scrollbar.removeEventListener('scroll', syncTable);
      tableWrap.removeEventListener('scroll', syncScrollbar);
      ro.disconnect();
    };
  }, [tableWrapRef]);

  return (
    <div ref={scrollbarRef} className="usage-table-top-scrollbar" aria-hidden="true">
      <table ref={trackRef} style={{ width: '100%', tableLayout: 'fixed', borderCollapse: 'collapse' }}>
        <tbody><tr><td style={{ padding: 0, height: '1px' }} /></tr></tbody>
      </table>
    </div>
  );
}

function usageResultDetail(record: UsageRecord) {
  const state = record.canceled ? 'canceled' : record.failed ? 'failed' : 'success';
  return [record.failure_status > 0 && (state !== 'success' || record.failure_status >= 400) ? `HTTP ${record.failure_status}` : '', record.failure_body.trim()].filter(Boolean).join(' · ');
}

function CopyErrorButton({ detail, onCopy }: { detail: string; onCopy: (detail: string) => void }) {
  const { t } = useI18n();
  return <button type="button" className="icon-button quiet tiny-button usage-error-copy" title={t('usage.events.copyError')} aria-label={t('usage.events.copyError')} onClick={() => onCopy(detail)}><Copy size={13} aria-hidden="true" /></button>;
}

function UsageResultCell({ record, onCopyError }: { record: UsageRecord; onCopyError: (detail: string) => void }) {
  const { t } = useI18n();
  const privacy = usePrivacyMask();
  const state = record.canceled ? 'canceled' : record.failed ? 'failed' : 'success';
  const detail = usageResultDetail(record);
  const shownDetail = privacy.text(detail);
  return (
    <td className="usage-result-cell align-left" title={shownDetail || t(`usage.result.${state}`)}>
      <span className={`usage-result ${state}`}><span className="usage-result-dot" />{t(`usage.result.${state}`)}</span>
      {detail ? (
        <div className={`usage-result-detail-line${state === 'success' ? '' : ' usage-result-detail'}`}>
          <small title={shownDetail}>{shownDetail}</small>
          <CopyErrorButton detail={detail} onCopy={onCopyError} />
        </div>
      ) : null}
    </td>
  );
}

// Top-level FunctionDeclaration preserved for AST localization tests; wrapped via MemoUsageEventCell below.
function UsageEventCell({
  record, columnKey, noRemarkLabel, showDate, dateLabel, compact, speedMode = 'total', onCopyError,
}: {
  record: UsageRecord;
  columnKey: EventColumnKey;
  noRemarkLabel: string;
  showDate?: boolean;
  dateLabel?: string;
  compact?: boolean;
  speedMode?: GenerationSpeedMode;
  onCopyError: (detail: string) => void;
}) {
  const { t, formatDate } = useI18n();
  const privacy = usePrivacyMask();

  switch (columnKey) {
    case 'time':
      return (
        <td className="usage-td-time usage-stacked-cell align-left" title={formatDate(record.timestamp)}>
          <strong>{formatTime(record.timestamp)}</strong>
          {showDate !== false ? <small>{dateLabel ?? formatEventDate(record.timestamp)}</small> : null}
        </td>
      );
    case 'model': {
      const model = usageModelDetails(record.model, record.alias, record.response_model, record.reasoning_effort);
      const effort = model.effort || 'auto';
      const tier = record.service_tier?.trim().toLowerCase() ?? '';
      const fast = tier === 'priority' || tier === 'fast' || tier === 'ultrafast';
      const modelTitle = [
        `${t('usage.model.request')}: ${model.requested}`,
        model.showResolved ? `${t('usage.model.upstream')}: ${model.resolved}` : '',
        model.showResponseInTooltip ? `${t('usage.model.response')}: ${model.response}` : '',
        model.showResponseInTooltip ? t('usage.model.responseHint') : '',
        `${t('usage.column.effort')}: ${effort}`,
      ].filter(Boolean).join('\n');
      return (
        <td className="usage-stacked-cell usage-td-model align-left" title={modelTitle}>
          <strong title={modelTitle}>{model.requested}</strong>
          <span className="usage-model-badges">
            <small className="usage-model-effort" title={effort}>{effort}</small>
            {fast ? <small className="usage-model-fast" title={record.service_tier}>{t(tier === 'ultrafast' ? 'aliases.ultrafast.title' : 'usage.speedMode.fast')}</small> : null}
          </span>
          {model.showResolved ? <small title={modelTitle}>{model.resolved}</small> : null}
          {model.mismatch ? <small className="usage-response-model" title={modelTitle}>{t('usage.model.response')}: {model.response}</small> : null}
        </td>
      );
    }
    case 'cost': {
      const cost = record.cost;
      const amount = cost ? formatUsdCost(cost.total) : '—';
      return (
        <td className="usage-td-cost usage-stacked-cell align-left" title={cost ? t('usage.cost.hint', { model: cost.pricing_model }) : t('usage.cost.unpriced')}>
          <strong>{amount}</strong>
          {!cost ? <small>{t('usage.cost.unpriced')}</small> : null}
        </td>
      );
    }
    case 'request': {
      const path = record.endpoint.trim().replace(/^(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|CONNECT|TRACE)\s+/i, '');
      return <td className="usage-stacked-cell usage-td-request align-left" title={path || undefined}><strong>{path || '—'}</strong></td>;
    }
    case 'provider': {
      const provider = usageProviderDetails(record.provider, record.auth_type);
      return (
        <td className="usage-td-provider usage-stacked-cell align-left" title={`${t('usage.provider.hint')}\nprovider: ${provider.rawProvider || '—'}\nauth_type: ${provider.rawAuthType || '—'}`}>
          <strong>{provider.name}</strong>
          <small className="usage-access-type">{provider.access || t('usage.provider.unknownAccess')}</small>
        </td>
      );
    }
    case 'source': {
      const credentialLabel = privacy.text(record.source_display || record.provider || '—');
      return <td className="usage-td-source align-left" title={credentialLabel}><span className="usage-event-source" title={credentialLabel}>{credentialLabel}</span></td>;
    }
    case 'key': {
      const remark = privacy.text(record.api_key_remark);
      return (
        <td className="usage-stacked-cell usage-td-key align-left">
          <strong title={record.api_key_display || undefined}>{record.api_key_display || '—'}</strong>
          <small title={remark}>{remark || noRemarkLabel}</small>
        </td>
      );
    }
    case 'cache': {
      const readStr = formatExactNumber(record.tokens.cache_read_tokens);
      const createStr = formatExactNumber(record.tokens.cache_creation_tokens);
      return (
        <td className="usage-td-token usage-td-cache align-left"
          title={`${t('usage.token.cacheRead')}: ${readStr} tokens${record.tokens.cache_creation_tokens > 0 ? ` / ${t('usage.token.cacheCreation')}: ${createStr} tokens` : ''}`}>
          <strong>{formatCacheReadRate({ inputTokens: record.tokens.input_tokens, cacheReadTokens: record.tokens.cache_read_tokens })}</strong>
          <div className="usage-event-metrics"><span className="tone-cache-read" title={`${t('usage.token.cacheRead')}: ${readStr}`} aria-label={`${t('usage.token.cacheRead')}: ${record.tokens.cache_read_tokens}`}><Database size={11} aria-hidden="true" />{compactNumber(record.tokens.cache_read_tokens)}</span></div>
          <div className="usage-event-metrics usage-cache-write"><span className="tone-cache-write" title={`${t('usage.token.cacheCreation')}: ${createStr}`} aria-label={`${t('usage.token.cacheCreation')}: ${record.tokens.cache_creation_tokens}`}><DatabaseZap size={11} aria-hidden="true" />{compactNumber(record.tokens.cache_creation_tokens)}</span></div>
        </td>
      );
    }
    case 'total': {
      const [totStr, inStr, outStr, reasStr] = [
        formatExactNumber(record.tokens.total_tokens), formatExactNumber(record.tokens.input_tokens),
        formatExactNumber(record.tokens.output_tokens), formatExactNumber(record.tokens.reasoning_tokens),
      ];
      return (
        <td className="usage-td-token usage-td-total align-left"
          title={compact ? `${totStr} tokens · ${t('usage.column.input')}: ${inStr} · ${t('usage.column.output')}: ${outStr} · ${t('usage.column.reasoning')}: ${reasStr}` : `${totStr} tokens`}>
          <strong>{compactNumber(record.tokens.total_tokens)}</strong>
          <div className="usage-event-metrics"><span className="tone-input" title={`${t('usage.column.input')}: ${inStr}`} aria-label={`${t('usage.column.input')}: ${record.tokens.input_tokens}`}><ArrowUp size={11} aria-hidden="true" />{compactNumber(record.tokens.input_tokens)}</span></div>
          <div className="usage-event-metrics">
            <span className="tone-output" title={`${t('usage.column.output')}: ${outStr}`} aria-label={`${t('usage.column.output')}: ${record.tokens.output_tokens}`}><ArrowDown size={11} aria-hidden="true" />{compactNumber(record.tokens.output_tokens)}</span>
            <span className="tone-reasoning" title={`${t('usage.column.reasoning')}: ${reasStr}`} aria-label={`${t('usage.column.reasoning')}: ${record.tokens.reasoning_tokens}`}><Brain size={11} aria-hidden="true" />{compactNumber(record.tokens.reasoning_tokens)}</span>
          </div>
        </td>
      );
    }
    case 'result':
      return <UsageResultCell record={record} onCopyError={onCopyError} />;
    case 'latency': {
      const [latencyTone, ttftTone] = [durationTone(record.latency_ms), durationTone(record.ttft_ms)];
      return (
        <td className="usage-td-latency align-center" title={`${t('usage.latency.ttft')}: ${record.ttft_ms == null ? '—' : `${record.ttft_ms} ms`}\n${t('usage.latency.elapsed')}: ${record.latency_ms} ms`}>
          <span className="usage-latency-cell">
            <span className="usage-latency-line"><span className="usage-latency-label">{t('usage.latency.ttft')}</span><span className={ttftTone ? `usage-latency-value ${ttftTone}` : 'usage-latency-value'}>{record.ttft_ms == null ? '—' : compactDuration(record.ttft_ms)}</span></span>
            <span className="usage-latency-line"><span className="usage-latency-label">{t('usage.latency.elapsed')}</span><span className={`usage-latency-value ${latencyTone}`}>{compactDuration(record.latency_ms)}</span></span>
          </span>
        </td>
      );
    }
    case 'speed': {
      const value = record.failed || record.canceled ? '—' : formatGenerationSpeed({ outputTokens: record.tokens.output_tokens, latencyMs: record.latency_ms, ttftMs: record.ttft_ms, mode: speedMode });
      return <td className="usage-td-speed align-left" title={value === '—' ? undefined : value}>{value}</td>;
    }
  }
}

const MemoUsageEventCell = memo(UsageEventCell);

const UsageEventRow = memo(function UsageEventRow({
  record, visibleColumns, noRemarkLabel, showDate, dateLabel, compact, speedMode, collapseErrors, isSelected, onSelect, onCopyError,
}: {
  record: UsageRecord;
  visibleColumns: readonly EventColumnDef[];
  noRemarkLabel: string;
  showDate: boolean;
  dateLabel: string;
  compact: boolean;
  speedMode: GenerationSpeedMode;
  collapseErrors: boolean;
  isSelected: boolean;
  onSelect: (record: UsageRecord) => void;
  onCopyError: (detail: string) => void;
}) {
  const privacy = usePrivacyMask();
  const detail = collapseErrors ? '' : usageResultDetail(record);
  return (
    <Fragment>
      <tr className={`usage-event-row${isSelected ? ' is-selected' : ''}`} onClick={(e) => {
        if ((e.target as HTMLElement | null)?.closest('button, a, input, select, [role="button"]')) return;
        onSelect(record);
      }}>
        {visibleColumns.map((col) => (
          <MemoUsageEventCell key={col.key} record={record} columnKey={col.key} noRemarkLabel={noRemarkLabel}
            showDate={showDate} dateLabel={dateLabel} compact={compact} speedMode={speedMode} onCopyError={onCopyError} />
        ))}
      </tr>
      {detail ? (
        <tr className="usage-event-error-row" onClick={(e) => { if (!(e.target as HTMLElement | null)?.closest('button')) onSelect(record); }}>
          <td colSpan={visibleColumns.length}><div className="usage-event-error-message">{privacy.text(detail)}<CopyErrorButton detail={detail} onCopy={onCopyError} /></div></td>
        </tr>
      ) : null}
    </Fragment>
  );
});

export function EventsView({ events, pageSize, query, onPage, onPageSizeChange, loading = false }: {
  events: UsageEventPage;
  pageSize: number;
  query: UsageEventQuery;
  onPage: (page: number) => void;
  onPageSizeChange: (pageSize: number) => void;
  loading?: boolean;
}) {
  const { t } = useI18n();
  const [widths, setWidths] = useState<Record<EventColumnKey, number>>(getInitialColumnWidths);
  const widthsRef = useRef(widths);
  const [visibleColumnKeys, setVisibleColumnKeys] = useState<EventColumnKey[]>(getInitialVisibleColumns);
  const [columnSettingsOpen, setColumnSettingsOpen] = useState(false);
  const [collapseErrors, setCollapseErrors] = useState(getInitialCollapseErrors);
  const [draftCollapseErrors, setDraftCollapseErrors] = useState(collapseErrors);
  const [speedMode, setCurrentSpeedMode] = useState<GenerationSpeedMode>(getSpeedMode);
  const [draftSpeedMode, setDraftSpeedMode] = useState<GenerationSpeedMode>(getSpeedMode);
  const [draftVisibleColumnKeys, setDraftVisibleColumnKeys] = useState<EventColumnKey[]>(visibleColumnKeys);
  const [resizingCol, setResizingCol] = useState<EventColumnKey | null>(null);
  const [exporting, setExporting] = useState(false);
  const [keyword, setKeyword] = useState('');
  const [selectedRecord, setSelectedRecord] = useState<UsageRecord | null>(null);
  const [scrollWindow, setScrollWindow] = useState<{ start: number; end: number } | null>(null);
  const feedback = useAppNotice();
  const { showNotice } = feedback;

  const copyError = useCallback((detail: string) => {
    void copyTextToClipboard(detail).then(() => showNotice({ key: 'usage.events.errorCopied' }), () => showNotice({ key: 'common.copyFailed' }, 'error'));
  }, [showNotice]);
  const copyRecordJson = useCallback((record: UsageRecord) => {
    void copyTextToClipboard(JSON.stringify(record, null, 2)).then(() => showNotice({ key: 'ui.phase3.eventJsonCopied' }), () => showNotice({ key: 'common.copyFailed' }, 'error'));
  }, [showNotice]);

  const visibleItems = useMemo(() => {
    const trimmed = keyword.trim().toLowerCase();
    if (!trimmed) return events.items;
    const tokens = trimmed.split(/\s+/).filter(Boolean);
    return events.items.filter((r) => {
      const hay = [r.model, r.alias, r.response_model ?? '', r.provider, r.source, r.source_display, r.api_key_display, r.api_key_remark, r.endpoint, r.request_id ?? '', r.id, r.client_agent ?? '', r.failure_status > 0 ? `http ${r.failure_status} ${r.failure_status}` : '', r.failure_body].join(' ').toLowerCase();
      return tokens.every((tok) => hay.includes(tok));
    });
  }, [events.items, keyword]);

  const dateLabels = useMemo(() => visibleItems.map((r) => formatEventDate(r.timestamp)), [visibleItems]);
  const activeSelectedRecord = useMemo(() => (
    selectedRecord ? visibleItems.find((i) => i.row_id === selectedRecord.row_id) ?? events.items.find((i) => i.row_id === selectedRecord.row_id) ?? selectedRecord : null
  ), [events.items, selectedRecord, visibleItems]);
  const selectedIndex = useMemo(() => (activeSelectedRecord ? visibleItems.findIndex((i) => i.row_id === activeSelectedRecord.row_id) : -1), [activeSelectedRecord, visibleItems]);

  const tableWrapRef = useRef<HTMLDivElement | null>(null);
  const resizeCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => () => resizeCleanupRef.current?.(), []);

  // Window large lists (>60 rows) when rendered in a real scrollable viewport; falls back to full list in SSR/zero-height containers.
  useEffect(() => {
    const wrap = tableWrapRef.current;
    if (!wrap || visibleItems.length <= VIRTUAL_THRESHOLD) { setScrollWindow(null); return; }
    let frame = 0;
    const update = () => {
      const viewport = wrap.clientHeight;
      if (viewport <= 0) { setScrollWindow(null); return; }
      const start = Math.max(0, Math.floor(wrap.scrollTop / ESTIMATED_ROW_HEIGHT) - VIRTUAL_OVERSCAN);
      const end = Math.min(visibleItems.length, Math.ceil((wrap.scrollTop + viewport) / ESTIMATED_ROW_HEIGHT) + VIRTUAL_OVERSCAN);
      setScrollWindow((cur) => (cur && cur.start === start && cur.end === end ? cur : { start, end }));
    };
    const schedule = () => { if (!frame) frame = window.requestAnimationFrame(() => { frame = 0; update(); }); };
    update();
    wrap.addEventListener('scroll', schedule, { passive: true });
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(schedule);
    ro?.observe(wrap);
    return () => {
      if (frame) window.cancelAnimationFrame(frame);
      wrap.removeEventListener('scroll', schedule);
      ro?.disconnect();
    };
  }, [visibleItems.length]);

  const visibleColumns = useMemo(() => {
    const set = new Set(visibleColumnKeys);
    return EVENT_COLUMNS.filter((c) => set.has(c.key));
  }, [visibleColumnKeys]);
  const isCompactDefault = useMemo(() => {
    const set = new Set(visibleColumnKeys);
    return visibleColumns.length === DEFAULT_EVENT_VISIBLE_COLUMNS.length && DEFAULT_EVENT_VISIBLE_COLUMNS.every((k) => set.has(k));
  }, [visibleColumnKeys, visibleColumns.length]);
  const isCustomized = EVENT_COLUMNS.some((c) => widths[c.key] !== c.defaultWidth);
  const noRemarkLabel = t('usage.key.noRemark');

  const commitWidths = (next: Record<EventColumnKey, number>) => {
    widthsRef.current = next;
    setWidths(next);
    try { usagePreferences.setItem(EVENT_COL_WIDTHS_STORAGE_KEY, JSON.stringify(next)); } catch {}
  };
  const resetAllWidths = () => commitWidths(Object.fromEntries(EVENT_COLUMNS.map((c) => [c.key, c.defaultWidth])) as Record<EventColumnKey, number>);
  const persistColumnWidth = (key: EventColumnKey, width: number) => commitWidths({ ...widthsRef.current, [key]: width });

  const openColumnSettings = () => {
    setDraftVisibleColumnKeys(visibleColumnKeys);
    setDraftCollapseErrors(collapseErrors);
    setDraftSpeedMode(speedMode);
    setColumnSettingsOpen(true);
  };
  const toggleDraftColumn = (key: EventColumnKey) => setDraftVisibleColumnKeys((cur) => (
    cur.includes(key) ? (cur.length > 1 ? cur.filter((k) => k !== key) : cur) : EVENT_COLUMNS.filter((c) => cur.includes(c.key) || c.key === key).map((c) => c.key)
  ));
  const applyColumnSettings = () => {
    const next = draftVisibleColumnKeys.length ? draftVisibleColumnKeys : getAllEventColumnKeys();
    setVisibleColumnKeys(next);
    try {
      usagePreferences.setItem(EVENT_VISIBLE_COLS_STORAGE_KEY, JSON.stringify(next));
      usagePreferences.setItem(EVENT_COLLAPSE_ERRORS_KEY, draftCollapseErrors ? '1' : '0');
    } catch {}
    setCollapseErrors(draftCollapseErrors);
    setSpeedMode(draftSpeedMode);
    setCurrentSpeedMode(draftSpeedMode);
    setColumnSettingsOpen(false);
  };

  const resetSingleColumn = (key: EventColumnKey, e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    const colDef = EVENT_COLUMNS.find((c) => c.key === key);
    if (colDef) persistColumnWidth(key, colDef.defaultWidth);
  };

  const handleResizeKeyDown = (key: EventColumnKey, e: KeyboardEvent<HTMLDivElement>) => {
    const col = EVENT_COLUMNS.find((c) => c.key === key);
    if (!col) return;
    const cur = widths[key] ?? col.defaultWidth;
    const step = e.shiftKey ? 25 : 10;
    const next = e.key === 'Home' ? col.defaultWidth : e.key === 'ArrowLeft' ? Math.max(col.minWidth, cur - step) : e.key === 'ArrowRight' ? Math.min(800, cur + step) : null;
    if (next !== null) { e.preventDefault(); persistColumnWidth(key, next); }
  };

  const handleResizeStart = (key: EventColumnKey, e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    resizeCleanupRef.current?.();
    const startX = e.clientX;
    const colDef = EVENT_COLUMNS.find((c) => c.key === key);
    const startWidth = widthsRef.current[key] ?? colDef?.defaultWidth ?? 100;
    const minWidth = colDef?.minWidth ?? 50;
    const table = e.currentTarget.closest('table');
    const column = table?.querySelector<HTMLElement>(`col[data-column="${key}"]`) ?? null;
    const header = e.currentTarget.closest('th');
    setResizingCol(key);
    document.body.classList.add('table-col-resizing');
    let currentWidth = startWidth;
    let frame = 0;
    const paintWidth = (w: number) => {
      widthsRef.current = { ...widthsRef.current, [key]: w };
      if (column) column.style.width = `${w}px`;
      if (header) header.style.width = `${w}px`;
      if (table) table.style.width = `${visibleColumns.reduce((s, c) => s + (widthsRef.current[c.key] ?? c.defaultWidth), 0)}px`;
    };
    const onPointerMove = (move: PointerEvent) => {
      currentWidth = Math.min(800, Math.max(minWidth, Math.round(startWidth + move.clientX - startX)));
      if (!frame) frame = window.requestAnimationFrame(() => { frame = 0; paintWidth(currentWidth); });
    };
    const cleanup = () => {
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('pointerup', onPointerUp);
      window.removeEventListener('pointercancel', onPointerUp);
      if (frame) window.cancelAnimationFrame(frame);
      document.body.classList.remove('table-col-resizing');
      resizeCleanupRef.current = null;
    };
    const onPointerUp = () => { paintWidth(currentWidth); cleanup(); setResizingCol(null); commitWidths(widthsRef.current); };
    window.addEventListener('pointermove', onPointerMove);
    window.addEventListener('pointerup', onPointerUp);
    window.addEventListener('pointercancel', onPointerUp);
    resizeCleanupRef.current = cleanup;
  };

  const totalTableWidth = visibleColumns.reduce((s, c) => s + (widthsRef.current[c.key] ?? widths[c.key] ?? c.defaultWidth), 0);
  const startRecordNum = events.total > 0 ? (events.page - 1) * pageSize + 1 : 0;
  const endRecordNum = Math.min(events.page * pageSize, events.total);

  const capabilities = useRuntimeCapabilities();
  const exportFilteredEvents = async () => {
    if (exporting || events.total === 0) return;
    setExporting(true);
    try {
      const exportFileName = usageEventsExportName();
      let path: string | null = null;
      if (capabilities.supportsNativeDialog) {
        path = await save({ title: t('usage.events.exportDialogTitle'), defaultPath: exportFileName, filters: [{ name: t('usage.events.exportFileType'), extensions: ['csv'] }] });
        if (!path) return;
      }
      const items: UsageRecord[] = [];
      for (let page = 1; ; page += 1) {
        const exported = await getUsageEvents({ query: { ...query, page, page_size: 5000 } });
        if (exported.page !== page || !exported.items.length) break;
        items.push(...exported.items);
        if (items.length >= exported.total || page >= exported.totalPages) break;
      }
      const csv = usageEventsCsv(items);
      if (capabilities.supportsNativeDialog && path) {
        await saveUsageEventsExport({ path, contents: csv });
      } else {
        const url = URL.createObjectURL(new Blob([`\uFEFF${csv}`], { type: 'text/csv;charset=utf-8' }));
        const a = document.createElement('a');
        a.href = url; a.download = exportFileName; document.body.appendChild(a); a.click(); a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      }
    } catch (e) { showNotice(String(e), 'error'); } finally { setExporting(false); }
  };

  const [winStart, winEnd] = scrollWindow ? [scrollWindow.start, scrollWindow.end] : [0, visibleItems.length];
  const slicedItems = scrollWindow ? visibleItems.slice(winStart, winEnd) : visibleItems;

  return (
    <section className={`panel usage-events-panel usage-request-log${isCompactDefault ? ' usage-events-compact' : ''}${collapseErrors ? '' : ' usage-events-errors-expanded'}`} aria-label={t('usage.events.title')} aria-busy={loading}>
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
      {loading && !events.items.length ? (
        <EmptyState className="usage-empty" role="status" icon={<Database size={20} />}>{t('usage.loading')}</EmptyState>
      ) : events.items.length ? (
        <div ref={tableWrapRef} className="usage-table-wrap" tabIndex={0} role="region" aria-label={t('usage.events.title')}>
          <table className="usage-events-table" style={{ width: `${totalTableWidth}px` }}>
            <colgroup>
              {visibleColumns.map((col) => <col key={col.key} data-column={col.key} style={{ width: `${widthsRef.current[col.key] ?? widths[col.key]}px` }} />)}
            </colgroup>
            <thead>
              <tr>
                {visibleColumns.map((col) => {
                  const label = t(col.labelKey);
                  return (
                    <th key={col.key} className={`usage-th-${col.key} align-${col.align}`} style={{ width: `${widthsRef.current[col.key] ?? widths[col.key]}px` }}>
                      <div className="usage-th-content" title={label}><span>{label}</span></div>
                      <div className={`usage-col-resizer ${resizingCol === col.key ? 'active' : ''}`} role="separator" tabIndex={0}
                        aria-label={`${label}: ${t('usage.events.resizeHint')}`} aria-orientation="vertical" aria-valuemin={col.minWidth} aria-valuemax={800}
                        aria-valuenow={widthsRef.current[col.key] ?? widths[col.key]} title={t('usage.events.resizeHint')}
                        onPointerDown={(e) => handleResizeStart(col.key, e)} onDoubleClick={(e) => resetSingleColumn(col.key, e)} onKeyDown={(e) => handleResizeKeyDown(col.key, e)} />
                    </th>
                  );
                })}
              </tr>
            </thead>
            <tbody>
              {winStart > 0 ? <tr aria-hidden="true"><td colSpan={visibleColumns.length} style={{ height: winStart * ESTIMATED_ROW_HEIGHT, padding: 0, border: 0 }} /></tr> : null}
              {slicedItems.map((record, offset) => {
                const index = winStart + offset;
                const dateLabel = dateLabels[index];
                const showDate = index === 0 || dateLabels[index - 1] !== dateLabel;
                return (
                  <UsageEventRow key={record.row_id} record={record} visibleColumns={visibleColumns} noRemarkLabel={noRemarkLabel}
                    showDate={showDate} dateLabel={dateLabel} compact={isCompactDefault} speedMode={speedMode} collapseErrors={collapseErrors}
                    isSelected={activeSelectedRecord?.row_id === record.row_id} onSelect={setSelectedRecord} onCopyError={copyError} />
                );
              })}
              {winEnd < visibleItems.length ? <tr aria-hidden="true"><td colSpan={visibleColumns.length} style={{ height: (visibleItems.length - winEnd) * ESTIMATED_ROW_HEIGHT, padding: 0, border: 0 }} /></tr> : null}
            </tbody>
          </table>
          {!visibleItems.length && keyword.trim() ? (
            <EmptyState className="usage-empty usage-events-search-empty" icon={<Search size={18} />}
              action={<button type="button" className="secondary-button small-button" onClick={() => setKeyword('')}>{t('ui.ux.clearFilters')}</button>}>
              {t('usage.empty')}
            </EmptyState>
          ) : null}
        </div>
      ) : <EmptyState className="usage-empty" icon={<TriangleAlert size={18} />}>{t('usage.empty')}</EmptyState>}

      {events.items.length > 0 ? <TableTopScrollbar tableWrapRef={tableWrapRef} /> : null}

      <div className="usage-events-footer">
        <div className="usage-events-footer-left">
          <SearchInput size="compact" containerClassName="usage-events-search" value={keyword} onChange={setKeyword} clearLabel={t('common.clear')}
            placeholder={t('ui.phase3.eventsSearchPlaceholder')} aria-label={t('ui.phase3.eventsSearchPlaceholder')} />
          <span className="usage-pagination-summary">
            {keyword.trim() ? t('ui.phase3.eventsFilteredCount', { matched: visibleItems.length, total: events.items.length })
              : t('usage.events.rangeSummary', { start: startRecordNum, end: endRecordNum, total: compactNumber(events.total) })}
          </span>
          <div className="usage-events-actions">
            <Button variant="secondary" size="sm" className="usage-col-settings-btn" onClick={openColumnSettings} title={t('usage.events.columnSettings')} aria-label={t('usage.events.columnSettings')} aria-haspopup="dialog" aria-expanded={columnSettingsOpen} icon={<Columns3 size={16} aria-hidden="true" />}>
              <span>{t('usage.events.columns')}</span>
            </Button>
            {isCustomized ? (
              <Button variant="secondary" size="sm" className="usage-col-reset-btn" onClick={resetAllWidths} title={t('usage.events.resetColumns')} aria-label={t('usage.events.resetColumns')} icon={<RotateCcw size={14} aria-hidden="true" />}>
                <span>{t('usage.events.resetColumns')}</span>
              </Button>
            ) : null}
            <Button variant="secondary" size="sm" disabled={loading || exporting || events.total === 0} onClick={() => void exportFilteredEvents()} title={t('usage.events.exportDescription')} icon={<Download size={14} aria-hidden="true" />}>
              <span>{exporting ? t('usage.events.exporting') : t('usage.events.exportPage')}</span>
            </Button>
          </div>
        </div>
        <div className="usage-pagination-controls">
          <Select className="usage-page-size-select" value={pageSize} disabled={loading} onChange={(e) => onPageSizeChange(Number(e.currentTarget.value))} aria-label={t('usage.events.pageSize', { size: pageSize })}>
            {[20, 50, 100, 200].map((size) => <option key={size} value={size}>{t('usage.events.pageSize', { size })}</option>)}
          </Select>
          <div className="usage-pagination-right">
            <Button variant="secondary" size="sm" disabled={loading || events.page <= 1} onClick={() => onPage(events.page - 1)} icon={<ChevronLeft size={14} aria-hidden="true" />}><span>{t('usage.previous')}</span></Button>
            <span className="usage-pagination-info">{events.page} / {Math.max(1, events.totalPages)}</span>
            <Button variant="secondary" size="sm" disabled={loading || events.page >= events.totalPages} onClick={() => onPage(events.page + 1)}><span>{t('usage.next')}</span><ChevronRight size={14} aria-hidden="true" /></Button>
          </div>
        </div>
      </div>

      {columnSettingsOpen ? (
        <Dialog className="config-dialog usage-column-dialog" tabIndex={-1} labelledBy="usage-column-dialog-title" onClose={() => setColumnSettingsOpen(false)} dismissOnBackdrop>
          <div className="usage-column-dialog-heading">
            <div><Columns3 size={19} aria-hidden="true" /><h2 id="usage-column-dialog-title">{t('usage.events.columnSettings')}</h2></div>
            <button type="button" className="icon-button quiet" onClick={() => setColumnSettingsOpen(false)} title={t('common.close')} aria-label={t('common.close')}><X size={17} /></button>
          </div>
          <p className="usage-column-dialog-description">{t('usage.events.columnSettingsDescription')}</p>
          <div className="usage-column-dialog-controls">
            <label className="usage-error-collapse-setting">
              <span><strong>{t('usage.events.collapseErrors')}</strong><small>{t('usage.events.collapseErrorsHint')}</small></span>
              <Switch checked={draftCollapseErrors} aria-label={t('usage.events.collapseErrors')} onChange={(e) => setDraftCollapseErrors(e.currentTarget.checked)} />
            </label>
            <div className="usage-error-collapse-setting">
              <span><strong>{t('usage.events.speedMode')}</strong><small>{t('usage.events.speedModeHint')}</small></span>
              <Select value={draftSpeedMode} onChange={(e) => setDraftSpeedMode(e.currentTarget.value as GenerationSpeedMode)} aria-label={t('usage.events.speedMode')}>
                <option value="total">{t('usage.events.speedModeTotal')}</option>
                <option value="ttft">{t('usage.events.speedModeTtft')}</option>
              </Select>
            </div>
          </div>
          <div className="usage-column-options">
            {EVENT_COLUMNS.map((col) => {
              const checked = draftVisibleColumnKeys.includes(col.key);
              return (
                <label key={col.key} className="usage-column-option">
                  <Checkbox checked={checked} disabled={checked && draftVisibleColumnKeys.length === 1} onChange={() => toggleDraftColumn(col.key)} />
                  <span>{t(col.labelKey)}</span>
                </label>
              );
            })}
          </div>
          <div className="usage-column-dialog-footer">
            <div className="usage-column-dialog-meta">
              <span>{t('usage.events.columnsSelected', { selected: draftVisibleColumnKeys.length, total: EVENT_COLUMNS.length })}</span>
              <button type="button" className="link-button muted usage-column-select-all" onClick={() => setDraftVisibleColumnKeys(getAllEventColumnKeys())}>{t('usage.events.selectAllColumns')}</button>
            </div>
            <div className="usage-column-dialog-actions">
              <button type="button" className="secondary-button" onClick={() => setColumnSettingsOpen(false)}>{t('common.cancel')}</button>
              <button type="button" className="primary-button" onClick={applyColumnSettings}>{t('usage.events.applyColumns')}</button>
            </div>
          </div>
        </Dialog>
      ) : null}

      {activeSelectedRecord ? (
        <UsageEventDetailDrawer
          record={activeSelectedRecord} speedMode={speedMode} noRemarkLabel={noRemarkLabel}
          hasPrev={selectedIndex > 0} hasNext={selectedIndex >= 0 && selectedIndex < visibleItems.length - 1}
          onPrev={() => { if (selectedIndex > 0) setSelectedRecord(visibleItems[selectedIndex - 1]); }}
          onNext={() => { if (selectedIndex >= 0 && selectedIndex < visibleItems.length - 1) setSelectedRecord(visibleItems[selectedIndex + 1]); }}
          onCopyError={copyError} onCopyJson={() => copyRecordJson(activeSelectedRecord)} onClose={() => setSelectedRecord(null)}
        />
      ) : null}
    </section>
  );
}

function UsageEventDetailDrawer({
  record, speedMode, noRemarkLabel, hasPrev, hasNext, onPrev, onNext, onCopyError, onCopyJson, onClose,
}: {
  record: UsageRecord; speedMode: GenerationSpeedMode; noRemarkLabel: string;
  hasPrev: boolean; hasNext: boolean; onPrev: () => void; onNext: () => void;
  onCopyError: (detail: string) => void; onCopyJson: () => void; onClose: () => void;
}) {
  const { t, formatDate } = useI18n();
  const privacy = usePrivacyMask();
  const state = record.canceled ? 'canceled' : record.failed ? 'failed' : 'success';
  const model = usageModelDetails(record.model, record.alias, record.response_model, record.reasoning_effort);
  const provider = usageProviderDetails(record.provider, record.auth_type);
  const errorDetail = usageResultDetail(record);
  const speedText = record.failed || record.canceled ? '—' : formatGenerationSpeed({ outputTokens: record.tokens.output_tokens, latencyMs: record.latency_ms, ttftMs: record.ttft_ms, mode: speedMode });
  const costText = record.cost ? formatUsdCost(record.cost.total) : t('usage.cost.unpriced');

  const sections: Array<{ title: string; grid?: boolean; rows: Array<{ label: string; value: ReactNode }> }> = [
    {
      title: t('ui.phase3.eventSectionRouting'),
      rows: [
        { label: t('usage.model.request'), value: <code>{model.requested || '—'}</code> },
        ...(model.showResolved ? [{ label: t('usage.model.upstream'), value: <code>{model.resolved}</code> }] : []),
        ...(record.response_model ? [{ label: t('usage.model.response'), value: <code>{record.response_model}</code> }] : []),
        { label: t('usage.column.provider'), value: `${provider.name} · ${provider.access || t('usage.provider.unknownAccess')}` },
        { label: t('usage.column.source'), value: privacy.text(record.source_display || record.source || '—') },
        { label: t('usage.column.key'), value: `${record.api_key_display || '—'} (${privacy.text(record.api_key_remark) || noRemarkLabel})` },
        { label: t('usage.column.request'), value: <code>{record.endpoint || '—'}</code> },
        { label: t('ui.phase3.eventRequestId'), value: <code>{record.request_id || record.id || '—'}</code> },
        ...(record.client_agent ? [{ label: t('ui.phase3.eventClientAgent'), value: record.client_agent }] : []),
      ],
    },
    {
      title: t('ui.phase3.eventSectionTiming'), grid: true,
      rows: [
        { label: t('usage.latency.elapsed'), value: <><strong>{compactDuration(record.latency_ms)}</strong>{` (${record.latency_ms}ms)`}</> },
        { label: t('usage.latency.ttft'), value: <strong>{record.ttft_ms == null ? '—' : compactDuration(record.ttft_ms)}</strong> },
        { label: t('usage.column.speed'), value: <strong>{speedText}</strong> },
        { label: t('usage.column.effort'), value: model.effort || 'auto' },
        ...(record.service_tier || record.response_service_tier ? [{ label: t('ui.phase3.eventServiceTier'), value: [record.service_tier, record.response_service_tier].filter(Boolean).join(' → ') }] : []),
      ],
    },
    {
      title: t('ui.phase3.eventSectionTokens'), grid: true,
      rows: [
        { label: t('usage.column.tokens'), value: <strong>{formatExactNumber(record.tokens.total_tokens)}</strong> },
        { label: t('usage.column.cost'), value: <><strong>{costText}</strong>{record.cost?.pricing_model ? ` (${record.cost.pricing_model})` : ''}</> },
        { label: t('usage.column.input'), value: formatExactNumber(record.tokens.input_tokens) },
        { label: t('usage.column.output'), value: formatExactNumber(record.tokens.output_tokens) },
        { label: t('usage.column.reasoning'), value: formatExactNumber(record.tokens.reasoning_tokens) },
        { label: t('usage.token.cacheRead'), value: `${formatExactNumber(record.tokens.cache_read_tokens)} (${formatCacheReadRate({ inputTokens: record.tokens.input_tokens, cacheReadTokens: record.tokens.cache_read_tokens })})` },
        { label: t('usage.token.cacheCreation'), value: formatExactNumber(record.tokens.cache_creation_tokens) },
      ],
    },
  ];

  return (
    <Dialog className="config-dialog usage-event-drawer" backdropClassName="usage-event-drawer-backdrop" labelledBy="usage-event-drawer-title" onClose={onClose} dismissOnBackdrop>
      <div className="usage-event-drawer-header">
        <div className="usage-event-drawer-title-group">
          <div className="usage-event-drawer-heading-row">
            <h2 id="usage-event-drawer-title">{t('ui.phase3.eventDetailTitle')}</h2>
            <span className={`usage-result ${state}`}><span className="usage-result-dot" />{t(`usage.result.${state}`)}</span>
          </div>
          <small>{formatDate(record.timestamp)}</small>
        </div>
        <div className="usage-event-drawer-controls">
          <IconButton size="sm" disabled={!hasPrev} onClick={onPrev} title={t('ui.phase3.eventPrev')} aria-label={t('ui.phase3.eventPrev')}><ChevronUp size={15} aria-hidden="true" /></IconButton>
          <IconButton size="sm" disabled={!hasNext} onClick={onNext} title={t('ui.phase3.eventNext')} aria-label={t('ui.phase3.eventNext')}><ChevronDown size={15} aria-hidden="true" /></IconButton>
          <Button variant="secondary" size="sm" onClick={onCopyJson} icon={<Copy size={13} aria-hidden="true" />}><span>{t('ui.phase3.eventCopyJson')}</span></Button>
          <IconButton size="sm" onClick={onClose} title={t('common.close')} aria-label={t('common.close')}><X size={16} aria-hidden="true" /></IconButton>
        </div>
      </div>
      <div className="usage-event-drawer-body">
        {errorDetail ? (
          <section className="usage-event-drawer-error">
            <div className="usage-event-drawer-section-head"><strong>{t('ui.phase3.eventSectionError')}</strong><CopyErrorButton detail={errorDetail} onCopy={onCopyError} /></div>
            <pre>{privacy.text(errorDetail)}</pre>
          </section>
        ) : null}
        {sections.map((section) => (
          <section className="surface-sunken usage-event-drawer-section" key={section.title}>
            <h3>{section.title}</h3>
            <dl className={`usage-event-drawer-dl${section.grid ? ' usage-event-drawer-dl--grid' : ''}`}>
              {section.rows.map((r) => <div key={r.label}><dt>{r.label}</dt><dd>{r.value}</dd></div>)}
            </dl>
          </section>
        ))}
      </div>
    </Dialog>
  );
}
