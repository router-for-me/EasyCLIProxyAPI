import { EmptyState } from '../components/EmptyState';
import { copyTextToClipboard } from '../services/clipboard';
import { Button, IconButton } from '../components/Button';
import { SearchInput } from '../components/SearchInput';
import { Checkbox } from '../components/Checkbox';
import { Switch } from '../components/Switch';
import { getUsageEvents, saveUsageEventsExport } from '../services/usage';
import type { UsageEventPage, UsageRecord, UsageEventQuery } from '../services/usage';
import { usagePreferences } from '../services/usagePreferences';
import { Fragment, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { save, useRuntimeCapabilities } from '../services/platform';
import { ArrowDown, ArrowUp, Brain, ChevronDown, ChevronLeft, ChevronRight, ChevronUp, Columns3, Copy, Database, DatabaseZap, Download, RotateCcw, Search, TriangleAlert, X } from 'lucide-react';
import { FloatingNotice, useAppNotice } from '../appNotice';
import { getCurrentLocale, useI18n } from '../i18n';
import { usePrivacyMask } from '../privacy';
import type { MessageKey } from '../i18n/resources';
import { formatCacheReadRate, formatGenerationSpeed, getSpeedMode, setSpeedMode, type GenerationSpeedMode } from '../services/usageMetrics';
import { Select } from '../components/Select';
import { formatDuration, formatUsageNumber } from '../services/usageNumber';
import { Dialog } from '../components/Dialog';
import { usageProviderDetails } from '../services/usageProvider';
import { usageModelDetails } from '../services/usageModel';

const compactNumber = (value: number) => formatUsageNumber(value, getCurrentLocale());
const compactDuration = (value: number) => formatDuration(value, getCurrentLocale());

const durationTone = (value: number | null | undefined) => {
  if (value == null || !Number.isFinite(value) || value < 0) return undefined;
  if (value >= 30_000) return 'tone-bad';
  if (value >= 15_000) return 'tone-warn';
  return 'tone-good';
};

const formatTime = (value: string) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : new Intl.DateTimeFormat(getCurrentLocale(), { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false }).format(date);
};
const formatEventDate = (value: string) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? '' : new Intl.DateTimeFormat(getCurrentLocale(), { year: 'numeric', month: '2-digit', day: '2-digit' }).format(date);
};
export type { UsageRecord } from '../services/usage';

export type { UsageEventPage } from '../services/usage';

type EventColumnKey =
  | 'time'
  | 'model'
  | 'provider'
  | 'source'
  | 'key'
  | 'cache'
  | 'cost'
  | 'total'
  | 'result'
  | 'latency'
  | 'speed'
  | 'request';

type EventColumnDef = {
  key: EventColumnKey;
  labelKey: MessageKey;
  defaultWidth: number;
  minWidth: number;
  align: 'left' | 'center' | 'right';
};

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

const DEFAULT_EVENT_VISIBLE_COLUMNS: readonly EventColumnKey[] = [
  'time', 'model', 'source', 'key', 'result', 'total', 'cache', 'latency', 'speed', 'cost',
];

const EVENT_COL_WIDTHS_STORAGE_KEY = 'cpa-gui.usage-events-col-widths.v4';
const LEGACY_EVENT_COL_WIDTHS_STORAGE_KEY = 'cpa-gui.usage-events-col-widths.v3';
const EVENT_VISIBLE_COLS_STORAGE_KEY = 'cpa-gui.usage-events-visible-cols.v6';
const LEGACY_EVENT_VISIBLE_COLS_STORAGE_KEY = 'cpa-gui.usage-events-visible-cols.v5';
const EVENT_COLLAPSE_ERRORS_KEY = 'cpa-gui.usage-events-collapse-errors.v1';
const getAllEventColumnKeys = () => EVENT_COLUMNS.map((column) => column.key);

export const getInitialVisibleColumns = (): EventColumnKey[] => {
  try {
    const currentRaw = usagePreferences.getItem(EVENT_VISIBLE_COLS_STORAGE_KEY);
    const previousRaw = usagePreferences.getItem(LEGACY_EVENT_VISIBLE_COLS_STORAGE_KEY);
    const raw = currentRaw ?? previousRaw
      ?? usagePreferences.getItem('cpa-gui.usage-events-visible-cols.v4')
      ?? usagePreferences.getItem('cpa-gui.usage-events-visible-cols.v3')
      ?? usagePreferences.getItem('cpa-gui.usage-events-visible-cols.v2');
    if (raw) {
      const parsed: unknown = JSON.parse(raw);
      if (Array.isArray(parsed)) {
        const knownKeys = new Set<EventColumnKey>(getAllEventColumnKeys());
        const seen = new Set<EventColumnKey>();
        const savedKeys = parsed.filter((key): key is EventColumnKey => {
          if (typeof key !== 'string' || !knownKeys.has(key as EventColumnKey) || seen.has(key as EventColumnKey)) {
            return false;
          }
          seen.add(key as EventColumnKey);
          return true;
        });
        if (savedKeys.length > 0) {
          return savedKeys;
        }
      }
    }
  } catch {
  }
  return [...DEFAULT_EVENT_VISIBLE_COLUMNS];
};

export const getInitialCollapseErrors = (): boolean => {
  try {
    const raw = usagePreferences.getItem(EVENT_COLLAPSE_ERRORS_KEY);
    if (raw === '0' || raw === 'false') return false;
  } catch {
  }
  return true;
};

export const getInitialColumnWidths = (): Record<EventColumnKey, number> => {
  const initial: Record<EventColumnKey, number> = {} as any;
  for (const col of EVENT_COLUMNS) {
    initial[col.key] = col.defaultWidth;
  }
  try {
    const currentRaw = usagePreferences.getItem(EVENT_COL_WIDTHS_STORAGE_KEY);
    const previousRaw = usagePreferences.getItem(LEGACY_EVENT_COL_WIDTHS_STORAGE_KEY);
    const raw = currentRaw ?? previousRaw
      ?? usagePreferences.getItem('cpa-gui.usage-events-col-widths.v2')
      ?? usagePreferences.getItem('cpa-gui.usage-events-col-widths.v1');
    if (raw) {
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === 'object') {
        for (const col of EVENT_COLUMNS) {
          if (
            typeof parsed[col.key] === 'number' &&
            Number.isFinite(parsed[col.key]) &&
            parsed[col.key] >= col.minWidth
          ) {
            initial[col.key] = Math.min(800, Math.round(parsed[col.key]));
          }
        }
      }
    }
  } catch {
  }
  return initial;
};

function usageEventsExportName(date = new Date()) {
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `usage-events-${date.getFullYear()}-${month}-${day}.csv`;
}

function usageEventsCsv(records: UsageRecord[]) {
  const headers = ['id', 'row_id', 'timestamp', 'api_key_display', 'api_key_remark', 'api_key_hash', 'source', 'source_display', 'provider', 'model', 'alias', 'response_model', 'reasoning_effort', 'endpoint', 'failed', 'canceled', 'failure_status', 'failure_body', 'latency_ms', 'ttft_ms', 'input_tokens', 'output_tokens', 'reasoning_tokens', 'cache_read_tokens', 'cache_creation_tokens', 'total_tokens', 'estimated_cost_usd', 'pricing_model'];
  const csvCell = (value: string | number | boolean | null) => {
    const text = value == null ? '' : String(value);
    const safe = typeof value === 'string' && /^[\s\u0000-\u001f]*[=+@-]/.test(text) ? `'${text}` : text;
    return `"${safe.replace(/"/g, '""')}"`;
  };
  const rows = records.map((record) => [record.id, record.row_id, record.timestamp, record.api_key_display, record.api_key_remark, record.api_key_hash, record.source, record.source_display, record.provider, record.model, record.alias, record.response_model ?? '', record.reasoning_effort, record.endpoint, record.failed, record.canceled, record.failure_status, record.failure_body, record.latency_ms, record.ttft_ms, record.tokens.input_tokens, record.tokens.output_tokens, record.tokens.reasoning_tokens, record.tokens.cache_read_tokens, record.tokens.cache_creation_tokens, record.tokens.total_tokens, record.cost?.total ?? null, record.cost?.pricing_model ?? '']);
  return '\uFEFF' + [headers, ...rows].map((row) => row.map(csvCell).join(',')).join('\r\n');
}

function TableTopScrollbar({
  tableWrapRef,
}: {
  tableWrapRef: React.RefObject<HTMLDivElement | null>;
}) {
  const scrollbarRef = useRef<HTMLDivElement | null>(null);
  const trackRef = useRef<HTMLTableElement | null>(null);

  useEffect(() => {
    const scrollbar = scrollbarRef.current;
    const track = trackRef.current;
    const tableWrap = tableWrapRef.current;
    if (!scrollbar || !track || !tableWrap) return;

    let lastScrollbarLeft = scrollbar.scrollLeft;
    let lastTableLeft = tableWrap.scrollLeft;

    const syncTable = () => {
      const left = scrollbar.scrollLeft;
      if (left === lastScrollbarLeft) return;
      lastScrollbarLeft = left;
      tableWrap.scrollLeft = left;
      lastTableLeft = tableWrap.scrollLeft;
    };

    const syncScrollbar = () => {
      const left = tableWrap.scrollLeft;
      if (left === lastTableLeft) return;
      lastTableLeft = left;
      scrollbar.scrollLeft = left;
      lastScrollbarLeft = scrollbar.scrollLeft;
    };

    // The track is a real table whose width is viewport + horizontal overflow,
    // so the native scroller reports no scrollbar once the content fits.
    const updateLayout = () => {
      const clientWidth = scrollbar.clientWidth;
      const maxScroll = Math.max(0, tableWrap.scrollWidth - tableWrap.clientWidth);
      const left = Math.min(tableWrap.scrollLeft, maxScroll);
      track.style.width = `${clientWidth + maxScroll}px`;
      scrollbar.classList.toggle('is-hidden', maxScroll <= 0);
      tableWrap.scrollLeft = left;
      scrollbar.scrollLeft = left;
      lastTableLeft = tableWrap.scrollLeft;
      lastScrollbarLeft = scrollbar.scrollLeft;
    };

    updateLayout();
    scrollbar.addEventListener('scroll', syncTable, { passive: true });
    tableWrap.addEventListener('scroll', syncScrollbar, { passive: true });

    const resizeObserver = new ResizeObserver(updateLayout);
    resizeObserver.observe(tableWrap);
    resizeObserver.observe(scrollbar);
    if (tableWrap.firstElementChild) resizeObserver.observe(tableWrap.firstElementChild);

    return () => {
      scrollbar.removeEventListener('scroll', syncTable);
      tableWrap.removeEventListener('scroll', syncScrollbar);
      resizeObserver.disconnect();
    };
  }, [tableWrapRef]);

  return (
    <div
      ref={scrollbarRef}
      className="usage-table-top-scrollbar"
      aria-hidden="true"
    >
      <table ref={trackRef} style={{ width: '100%', tableLayout: 'fixed', borderCollapse: 'collapse' }}>
        <tbody><tr><td style={{ padding: 0, height: '1px' }} /></tr></tbody>
      </table>
    </div>
  );
}

function usageResultDetail(record: UsageRecord) {
  const state = record.canceled ? 'canceled' : record.failed ? 'failed' : 'success';
  return [
    record.failure_status > 0 && (state !== 'success' || record.failure_status >= 400) ? `HTTP ${record.failure_status}` : '',
    record.failure_body.trim(),
  ]
    .filter(Boolean)
    .join(' · ');
}

function CopyErrorButton({ detail, onCopy }: { detail: string; onCopy: (detail: string) => void }) {
  const { t } = useI18n();
  return <button type="button" className="icon-button quiet tiny-button usage-error-copy"
    title={t('usage.events.copyError')} aria-label={t('usage.events.copyError')}
    onClick={() => onCopy(detail)}><Copy size={13} aria-hidden="true" /></button>;
}

function UsageResultCell({ record, onCopyError }: { record: UsageRecord; onCopyError: (detail: string) => void }) {
  const { t } = useI18n();
  const privacy = usePrivacyMask();
  const state = record.canceled ? 'canceled' : record.failed ? 'failed' : 'success';
  const detail = usageResultDetail(record);
  const shownDetail = privacy.text(detail);
  return (
    <td className="usage-result-cell align-left" title={shownDetail || t(`usage.result.${state}`)}>
      <span className={`usage-result ${state}`}>
        <span className="usage-result-dot" />
        {t(`usage.result.${state}`)}
      </span>
      {detail ? (
        <div className={`usage-result-detail-line${state === 'success' ? '' : ' usage-result-detail'}`}>
          <small title={shownDetail}>{shownDetail}</small>
          <CopyErrorButton detail={detail} onCopy={onCopyError} />
        </div>
      ) : null}
    </td>
  );
}

function UsageEventCell({
  record,
  columnKey,
  noRemarkLabel,
  showDate,
  compact,
  speedMode = "total",
  onCopyError,
}: {
  record: UsageRecord;
  columnKey: EventColumnKey;
  noRemarkLabel: string;
  showDate?: boolean;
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
          {showDate !== false ? <small>{formatEventDate(record.timestamp)}</small> : null}
        </td>
      );
    case 'model': {
      const model = usageModelDetails(record.model, record.alias, record.response_model, record.reasoning_effort);
      const effort = model.effort || 'auto';
      const tier = record.service_tier?.trim().toLowerCase() ?? '';
      const fast = ['priority', 'fast', 'ultrafast'].includes(tier);
      const modelTitle = [
        `${t('usage.model.request')}: ${model.requested}`,
        model.showResolved ? `${t('usage.model.upstream')}: ${model.resolved}` : '',
        model.showResponseInTooltip ? `${t('usage.model.response')}: ${model.response}` : '',
        model.mismatch ? t('usage.model.mismatch') : '',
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
          {model.mismatch ? (
            <small className="usage-response-model" title={modelTitle}>
              {t('usage.model.response')}: {model.response}
            </small>
          ) : null}
          {model.mismatch ? <span className="usage-model-mismatch">{t('usage.model.mismatch')}</span> : null}
        </td>
      );
    }
    case 'cost': {
      const cost = record.cost;
      const amount = cost ? new Intl.NumberFormat(getCurrentLocale(), {
        style: 'currency', currency: 'USD', currencyDisplay: 'narrowSymbol', minimumFractionDigits: 2, maximumFractionDigits: 6,
      }).format(cost.total) : '—';
      return <td className="usage-td-cost usage-stacked-cell align-left" title={cost ? t('usage.cost.hint', { model: cost.pricing_model }) : t('usage.cost.unpriced')}>
        <strong>{amount}</strong>
        {!cost ? <small>{t('usage.cost.unpriced')}</small> : null}
      </td>;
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
    case 'source':
      {
        const credentialLabel = privacy.text(record.source_display || record.provider || '—');
      return (
        <td className="usage-td-source align-left" title={credentialLabel}>
          <span className="usage-event-source" title={credentialLabel}>
            {credentialLabel}
          </span>
        </td>
      );
      }
    case 'key':
      return (
        <td className="usage-stacked-cell usage-td-key align-left">
          <strong title={record.api_key_display || undefined}>{record.api_key_display || '—'}</strong>
          <small title={privacy.text(record.api_key_remark)}>{privacy.text(record.api_key_remark) || noRemarkLabel}</small>
        </td>
      );
    case 'cache':
      return (
        <td
          className="usage-td-token usage-td-cache align-left"
          title={`${t('usage.token.cacheRead')}: ${record.tokens.cache_read_tokens.toLocaleString()} tokens${
            record.tokens.cache_creation_tokens > 0
              ? ` / ${t('usage.token.cacheCreation')}: ${record.tokens.cache_creation_tokens.toLocaleString()} tokens`
              : ''
          }`}
        >
          <strong>{formatCacheReadRate({ inputTokens: record.tokens.input_tokens, cacheReadTokens: record.tokens.cache_read_tokens })}</strong>
          <div className="usage-event-metrics"><span className="tone-cache-read" title={`${t('usage.token.cacheRead')}: ${record.tokens.cache_read_tokens.toLocaleString()}`} aria-label={`${t('usage.token.cacheRead')}: ${record.tokens.cache_read_tokens}`}><Database size={11} aria-hidden="true" />{compactNumber(record.tokens.cache_read_tokens)}</span></div>
          <div className="usage-event-metrics usage-cache-write"><span className="tone-cache-write" title={`${t('usage.token.cacheCreation')}: ${record.tokens.cache_creation_tokens.toLocaleString()}`} aria-label={`${t('usage.token.cacheCreation')}: ${record.tokens.cache_creation_tokens}`}><DatabaseZap size={11} aria-hidden="true" />{compactNumber(record.tokens.cache_creation_tokens)}</span></div>
        </td>
      );
    case 'total':
      return (
        <td
          className="usage-td-token usage-td-total align-left"
          title={compact
            ? `${record.tokens.total_tokens.toLocaleString()} tokens · ${t('usage.column.input')}: ${record.tokens.input_tokens.toLocaleString()} · ${t('usage.column.output')}: ${record.tokens.output_tokens.toLocaleString()} · ${t('usage.column.reasoning')}: ${record.tokens.reasoning_tokens.toLocaleString()}`
            : `${record.tokens.total_tokens.toLocaleString()} tokens`}
        >
          <strong>{compactNumber(record.tokens.total_tokens)}</strong>
          <div className="usage-event-metrics"><span className="tone-input" title={`${t('usage.column.input')}: ${record.tokens.input_tokens.toLocaleString()}`} aria-label={`${t('usage.column.input')}: ${record.tokens.input_tokens}`}><ArrowUp size={11} aria-hidden="true" />{compactNumber(record.tokens.input_tokens)}</span></div>
          <div className="usage-event-metrics">
            <span className="tone-output" title={`${t('usage.column.output')}: ${record.tokens.output_tokens.toLocaleString()}`} aria-label={`${t('usage.column.output')}: ${record.tokens.output_tokens}`}><ArrowDown size={11} aria-hidden="true" />{compactNumber(record.tokens.output_tokens)}</span>
            <span className="tone-reasoning" title={`${t('usage.column.reasoning')}: ${record.tokens.reasoning_tokens.toLocaleString()}`} aria-label={`${t('usage.column.reasoning')}: ${record.tokens.reasoning_tokens}`}><Brain size={11} aria-hidden="true" />{compactNumber(record.tokens.reasoning_tokens)}</span>
          </div>
        </td>
      );
    case 'result':
      return <UsageResultCell record={record} onCopyError={onCopyError} />;
    case 'latency': {
      const latencyTone = durationTone(record.latency_ms);
      const ttftTone = durationTone(record.ttft_ms);
      const latencyTitle = [
        `${t('usage.latency.ttft')}: ${record.ttft_ms == null ? '—' : `${record.ttft_ms} ms`}`,
        `${t('usage.latency.elapsed')}: ${record.latency_ms} ms`,
      ].join('\n');
      return (
        <td className="usage-td-latency align-center" title={latencyTitle}>
          <span className="usage-latency-cell">
          <span className="usage-latency-line">
            <span className="usage-latency-label">{t('usage.latency.ttft')}</span>
            <span className={ttftTone ? `usage-latency-value ${ttftTone}` : 'usage-latency-value'}>{record.ttft_ms == null ? '—' : compactDuration(record.ttft_ms)}</span>
          </span>
          <span className="usage-latency-line">
            <span className="usage-latency-label">{t('usage.latency.elapsed')}</span>
            <span className={`usage-latency-value ${latencyTone}`}>{compactDuration(record.latency_ms)}</span>
          </span>
          </span>
        </td>
      );
    }
    case 'speed': {
        const value =
          record.failed || record.canceled
            ? '—'
            : formatGenerationSpeed({
                outputTokens: record.tokens.output_tokens,
                latencyMs: record.latency_ms,
                ttftMs: record.ttft_ms,
                mode: speedMode,
              });
      return <td className="usage-td-speed align-left" title={value === '—' ? undefined : value}>{value}</td>;
    }
  }
}

export function EventsView({
  events,
  pageSize,
  query,
  onPage,
  onPageSizeChange,
  loading = false,
}: {
  events: UsageEventPage;
  pageSize: number;
  query: UsageEventQuery;
  onPage: (page: number) => void;
  onPageSizeChange: (pageSize: number) => void;
  loading?: boolean;
}) {
  const { t } = useI18n();
  const privacy = usePrivacyMask();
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
  const feedback = useAppNotice();
  const copyError = async (detail: string) => {
    try {
      await copyTextToClipboard(detail);
      feedback.showNotice({ key: 'usage.events.errorCopied' });
    } catch {
      feedback.showNotice({ key: 'common.copyFailed' }, 'error');
    }
  };

  const copyRecordJson = async (record: UsageRecord) => {
    try {
      await copyTextToClipboard(JSON.stringify(record, null, 2));
      feedback.showNotice({ key: 'ui.phase3.eventJsonCopied' });
    } catch {
      feedback.showNotice({ key: 'common.copyFailed' }, 'error');
    }
  };

  const visibleItems = useMemo(() => {
    const trimmed = keyword.trim().toLowerCase();
    if (!trimmed) return events.items;
    const tokens = trimmed.split(/\s+/).filter(Boolean);
    return events.items.filter((record) => {
      const haystack = [
        record.model,
        record.alias,
        record.response_model ?? '',
        record.provider,
        record.source,
        record.source_display,
        record.api_key_display,
        record.api_key_remark,
        record.endpoint,
        record.request_id ?? '',
        record.id,
        record.client_agent ?? '',
        record.failure_status > 0 ? `http ${record.failure_status} ${record.failure_status}` : '',
        record.failure_body,
      ]
        .join(' ')
        .toLowerCase();
      return tokens.every((token) => haystack.includes(token));
    });
  }, [events.items, keyword]);

  const activeSelectedRecord = useMemo(() => {
    if (!selectedRecord) return null;
    return visibleItems.find((item) => item.row_id === selectedRecord.row_id)
      ?? events.items.find((item) => item.row_id === selectedRecord.row_id)
      ?? selectedRecord;
  }, [events.items, selectedRecord, visibleItems]);

  const selectedIndex = useMemo(
    () => (activeSelectedRecord ? visibleItems.findIndex((item) => item.row_id === activeSelectedRecord.row_id) : -1),
    [activeSelectedRecord, visibleItems],
  );

  const tableWrapRef = useRef<HTMLDivElement | null>(null);
  const resizeCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => () => resizeCleanupRef.current?.(), []);

  const visibleColumnKeySet = new Set(visibleColumnKeys);
  const visibleColumns = EVENT_COLUMNS.filter((column) => visibleColumnKeySet.has(column.key));
  const isCompactDefault = visibleColumns.length === DEFAULT_EVENT_VISIBLE_COLUMNS.length
    && DEFAULT_EVENT_VISIBLE_COLUMNS.every((key) => visibleColumnKeySet.has(key));
  const isCustomized = EVENT_COLUMNS.some((col) => widths[col.key] !== col.defaultWidth);
  const noRemarkLabel = t('usage.key.noRemark');

  const commitWidths = (next: Record<EventColumnKey, number>) => {
    widthsRef.current = next;
    setWidths(next);
  };

  const resetAllWidths = () => {
    const defaults: Record<EventColumnKey, number> = {} as any;
    for (const col of EVENT_COLUMNS) {
      defaults[col.key] = col.defaultWidth;
    }
    commitWidths(defaults);
    try {
      usagePreferences.setItem(EVENT_COL_WIDTHS_STORAGE_KEY, JSON.stringify(defaults));
    } catch {}
  };

  const openColumnSettings = () => {
    setDraftVisibleColumnKeys(visibleColumnKeys);
    setDraftCollapseErrors(collapseErrors);
    setDraftSpeedMode(speedMode);
    setColumnSettingsOpen(true);
  };

  const toggleDraftColumn = (key: EventColumnKey) => {
    setDraftVisibleColumnKeys((current) => {
      if (current.includes(key)) {
        return current.length > 1 ? current.filter((columnKey) => columnKey !== key) : current;
      }
      return EVENT_COLUMNS.filter(
        (column) => current.includes(column.key) || column.key === key
      ).map((column) => column.key);
    });
  };

  const applyColumnSettings = () => {
    const next =
      draftVisibleColumnKeys.length > 0 ? draftVisibleColumnKeys : getAllEventColumnKeys();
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

  const resetVisibleColumns = () => {
    setDraftVisibleColumnKeys(getAllEventColumnKeys());
  };

  const resetSingleColumn = (key: EventColumnKey, e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    const colDef = EVENT_COLUMNS.find((c) => c.key === key);
    if (!colDef) return;
    const next = { ...widthsRef.current, [key]: colDef.defaultWidth };
    commitWidths(next);
    try {
      usagePreferences.setItem(EVENT_COL_WIDTHS_STORAGE_KEY, JSON.stringify(next));
    } catch {}
  };

  const persistColumnWidth = (key: EventColumnKey, width: number) => {
    const next = { ...widthsRef.current, [key]: width };
    commitWidths(next);
    try {
      usagePreferences.setItem(EVENT_COL_WIDTHS_STORAGE_KEY, JSON.stringify(next));
    } catch {}
  };

  const handleResizeKeyDown = (key: EventColumnKey, event: KeyboardEvent<HTMLDivElement>) => {
    const column = EVENT_COLUMNS.find((item) => item.key === key);
    if (!column) return;
    const current = widths[key] ?? column.defaultWidth;
    const step = event.shiftKey ? 25 : 10;
    const next = event.key === 'Home'
      ? column.defaultWidth
      : event.key === 'ArrowLeft'
        ? Math.max(column.minWidth, current - step)
        : event.key === 'ArrowRight'
          ? Math.min(800, current + step)
          : null;
    if (next === null) return;
    event.preventDefault();
    persistColumnWidth(key, next);
  };

  const handleResizeStart = (key: EventColumnKey, e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();

    resizeCleanupRef.current?.();
    const startX = e.clientX;
    const startWidth =
      widthsRef.current[key] ?? EVENT_COLUMNS.find((c) => c.key === key)?.defaultWidth ?? 100;
    const colDef = EVENT_COLUMNS.find((c) => c.key === key);
    const minWidth = colDef?.minWidth ?? 50;
    const table = e.currentTarget.closest('table');
    const column = table?.querySelector<HTMLElement>(`col[data-column="${key}"]`) ?? null;
    const header = e.currentTarget.closest('th');

    setResizingCol(key);
    document.body.classList.add('table-col-resizing');

    let currentWidth = startWidth;
    let frame = 0;

    const paintWidth = (nextWidth: number) => {
      widthsRef.current = { ...widthsRef.current, [key]: nextWidth };
      if (column) column.style.width = `${nextWidth}px`;
      if (header) header.style.width = `${nextWidth}px`;
      if (table) {
        const total = visibleColumns.reduce(
          (sum, item) => sum + (widthsRef.current[item.key] ?? item.defaultWidth),
          0,
        );
        table.style.width = `${total}px`;
      }
    };

    const onPointerMove = (moveEvent: PointerEvent) => {
      const delta = moveEvent.clientX - startX;
      currentWidth = Math.min(800, Math.max(minWidth, Math.round(startWidth + delta)));
      if (frame) return;
      frame = window.requestAnimationFrame(() => {
        frame = 0;
        paintWidth(currentWidth);
      });
    };

    const cleanup = () => {
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('pointerup', onPointerUp);
      window.removeEventListener('pointercancel', onPointerUp);
      if (frame) window.cancelAnimationFrame(frame);
      document.body.classList.remove('table-col-resizing');
      resizeCleanupRef.current = null;
    };

    const onPointerUp = () => {
      paintWidth(currentWidth);
      cleanup();
      setResizingCol(null);
      const next = widthsRef.current;
      setWidths(next);
      try {
        usagePreferences.setItem(EVENT_COL_WIDTHS_STORAGE_KEY, JSON.stringify(next));
      } catch {}
    };

    window.addEventListener('pointermove', onPointerMove);
    window.addEventListener('pointerup', onPointerUp);
    window.addEventListener('pointercancel', onPointerUp);
    resizeCleanupRef.current = cleanup;
  };

  const totalTableWidth = visibleColumns.reduce(
    (sum, col) => sum + (widthsRef.current[col.key] ?? widths[col.key] ?? col.defaultWidth),
    0
  );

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
        path = await save({
          title: t('usage.events.exportDialogTitle'),
          defaultPath: exportFileName,
          filters: [{ name: t('usage.events.exportFileType'), extensions: ['csv'] }],
        });
        if (!path) return;
      }
      const items: UsageRecord[] = [];
      const pageSize = 5000;
      for (let page = 1; ; page += 1) {
        const exported = await getUsageEvents({
          query: { ...query, page, page_size: pageSize },
        });
        if (exported.page !== page || exported.items.length === 0) break;
        items.push(...exported.items);
        if (items.length >= exported.total || page >= exported.totalPages) break;
      }
      const csv = usageEventsCsv(items);
      if (capabilities.supportsNativeDialog && path) {
        await saveUsageEventsExport({ path, contents: csv });
      } else {
        const blob = new Blob([`\uFEFF${csv}`], { type: 'text/csv;charset=utf-8' });
        const url = URL.createObjectURL(blob);
        const anchor = document.createElement('a');
        anchor.href = url;
        anchor.download = exportFileName;
        document.body.appendChild(anchor);
        anchor.click();
        anchor.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      }
    } catch (error) {
      feedback.showNotice(String(error), 'error');
    } finally {
      setExporting(false);
    }
  };

  return (
    <section className={`panel usage-events-panel usage-request-log${isCompactDefault ? ' usage-events-compact' : ''}${collapseErrors ? '' : ' usage-events-errors-expanded'}`} aria-label={t('usage.events.title')} aria-busy={loading}>
      <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
      {loading && events.items.length === 0 ? <EmptyState className="usage-empty" role="status" icon={<Database size={20} />}>{t('usage.loading')}</EmptyState> : events.items.length ? (
        <div ref={tableWrapRef} className="usage-table-wrap" tabIndex={0} role="region" aria-label={t('usage.events.title')}>
          <table
            className="usage-events-table"
            style={{ width: `${totalTableWidth}px` }}
          >
            <colgroup>
              {visibleColumns.map((col) => (
                <col key={col.key} data-column={col.key} style={{ width: `${widthsRef.current[col.key] ?? widths[col.key]}px` }} />
              ))}
            </colgroup>
            <thead>
              <tr>
                {visibleColumns.map((col) => {
                  const label = t(col.labelKey);
                  return (
                    <th
                      key={col.key}
                      className={`usage-th-${col.key} align-${col.align}`}
                      style={{ width: `${widthsRef.current[col.key] ?? widths[col.key]}px` }}
                    >
                      <div className="usage-th-content" title={label}>
                        <span>{label}</span>
                      </div>
                      <div
                        className={`usage-col-resizer ${resizingCol === col.key ? 'active' : ''}`}
                        role="separator"
                        tabIndex={0}
                        aria-label={`${label}: ${t('usage.events.resizeHint')}`}
                        aria-orientation="vertical"
                        aria-valuemin={col.minWidth}
                        aria-valuemax={800}
                        aria-valuenow={widthsRef.current[col.key] ?? widths[col.key]}
                        onPointerDown={(e) => handleResizeStart(col.key, e)}
                        onDoubleClick={(e) => resetSingleColumn(col.key, e)}
                        onKeyDown={(event) => handleResizeKeyDown(col.key, event)}
                        title={t('usage.events.resizeHint')}
                      />
                    </th>
                  );
                })}
              </tr>
            </thead>
            <tbody>
              {visibleItems.map((record, index) => {
                const previousRecord = visibleItems[index - 1];
                const showDate = index === 0
                  || !previousRecord
                  || formatEventDate(previousRecord.timestamp) !== formatEventDate(record.timestamp);
                const detail = usageResultDetail(record);
                const isSelected = activeSelectedRecord?.row_id === record.row_id;
                return (
                  <Fragment key={record.row_id}>
                    <tr
                      className={`usage-event-row${isSelected ? ' is-selected' : ''}`}
                      onClick={(event) => {
                        const target = event.target as HTMLElement | null;
                        if (target?.closest('button, a, input, select, [role="button"]')) return;
                        setSelectedRecord(record);
                      }}
                    >
                      {visibleColumns.map((column) => (
                        <UsageEventCell
                          key={column.key}
                          record={record}
                          columnKey={column.key}
                          noRemarkLabel={noRemarkLabel}
                          showDate={showDate}
                          compact={isCompactDefault}
                          speedMode={speedMode}
                          onCopyError={(detail) => void copyError(detail)}
                        />
                      ))}
                    </tr>
                    {!collapseErrors && detail ? (
                      <tr className="usage-event-error-row" onClick={(event) => {
                        const target = event.target as HTMLElement | null;
                        if (target?.closest('button')) return;
                        setSelectedRecord(record);
                      }}>
                        <td colSpan={visibleColumns.length}>
                          <div className="usage-event-error-message">{privacy.text(detail)}<CopyErrorButton detail={detail} onCopy={(value) => void copyError(value)} /></div>
                        </td>
                      </tr>
                    ) : null}
                  </Fragment>
                );
              })}
            </tbody>
          </table>
          {visibleItems.length === 0 && keyword.trim() ? (
            <EmptyState
              className="usage-empty usage-events-search-empty"
              icon={<Search size={18} />}
              action={(
                <button type="button" className="secondary-button small-button" onClick={() => setKeyword('')}>
                  {t('ui.ux.clearFilters')}
                </button>
              )}
            >
              {t('usage.empty')}
            </EmptyState>
          ) : null}
        </div>
      ) : (
        <UsageEmpty />
      )}

      {events.items.length > 0 ? <TableTopScrollbar tableWrapRef={tableWrapRef} /> : null}

      <div className="usage-events-footer">
        <div className="usage-events-footer-left">
          <SearchInput
            size="compact"
            containerClassName="usage-events-search"
            value={keyword}
            onChange={setKeyword}
            clearLabel={t('common.clear')}
            placeholder={t('ui.phase3.eventsSearchPlaceholder')}
            aria-label={t('ui.phase3.eventsSearchPlaceholder')}
          />
          <span className="usage-pagination-summary">
            {keyword.trim()
              ? t('ui.phase3.eventsFilteredCount', { matched: visibleItems.length, total: events.items.length })
              : t('usage.events.rangeSummary', { start: startRecordNum, end: endRecordNum, total: compactNumber(events.total) })}
          </span>
          <div className="usage-events-actions">
          <Button
            variant="secondary"
            size="sm"
            className="usage-col-settings-btn"
            onClick={openColumnSettings}
            title={t('usage.events.columnSettings')}
            aria-label={t('usage.events.columnSettings')}
            aria-haspopup="dialog"
            aria-expanded={columnSettingsOpen}
            icon={<Columns3 size={16} aria-hidden="true" />}
          >
            <span>{t('usage.events.columns')}</span>
          </Button>
          {isCustomized ? (
            <Button
              variant="secondary"
              size="sm"
              className="usage-col-reset-btn"
              onClick={resetAllWidths}
              title={t('usage.events.resetColumns')}
              aria-label={t('usage.events.resetColumns')}
              icon={<RotateCcw size={14} aria-hidden="true" />}
            >
              <span>{t('usage.events.resetColumns')}</span>
            </Button>
          ) : null}
          <Button variant="secondary" size="sm" disabled={loading || exporting || events.total === 0} onClick={() => void exportFilteredEvents()} title={t('usage.events.exportDescription')} icon={<Download size={14} aria-hidden="true" />}>
            <span>{exporting ? t('usage.events.exporting') : t('usage.events.exportPage')}</span>
          </Button>
          </div>
        </div>
        <div className="usage-pagination-controls">
          <Select className="usage-page-size-select" value={pageSize} disabled={loading} onChange={(event) => onPageSizeChange(Number(event.currentTarget.value))} aria-label={t('usage.events.pageSize', { size: pageSize })}>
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
        <Dialog
          className="config-dialog usage-column-dialog"
          tabIndex={-1}
          labelledBy="usage-column-dialog-title"
          onClose={() => setColumnSettingsOpen(false)}
          dismissOnBackdrop
        >
          <div className="usage-column-dialog-heading">
            <div>
              <Columns3 size={19} aria-hidden="true" />
              <h2 id="usage-column-dialog-title">{t('usage.events.columnSettings')}</h2>
            </div>
            <button
              type="button"
              className="icon-button quiet"
              onClick={() => setColumnSettingsOpen(false)}
              title={t('common.close')}
              aria-label={t('common.close')}
            >
              <X size={17} />
            </button>
          </div>
          <p className="usage-column-dialog-description">
            {t('usage.events.columnSettingsDescription')}
          </p>
          <div className="usage-column-dialog-controls">
          <label className="usage-error-collapse-setting">
            <span>
              <strong>{t('usage.events.collapseErrors')}</strong>
              <small>{t('usage.events.collapseErrorsHint')}</small>
            </span>
            <Switch checked={draftCollapseErrors} aria-label={t('usage.events.collapseErrors')} onChange={(event) => setDraftCollapseErrors(event.currentTarget.checked)} />
          </label>
            <div className="usage-error-collapse-setting">
              <span>
                <strong>{t('usage.events.speedMode')}</strong>
                <small>{t('usage.events.speedModeHint')}</small>
              </span>
              <Select
                value={draftSpeedMode}
                onChange={(event) => setDraftSpeedMode(event.currentTarget.value as GenerationSpeedMode)}
                aria-label={t('usage.events.speedMode')}
              >
                <option value="total">{t('usage.events.speedModeTotal')}</option>
                <option value="ttft">{t('usage.events.speedModeTtft')}</option>
              </Select>
            </div>
          </div>
          <div className="usage-column-options">
            {EVENT_COLUMNS.map((column) => {
              const checked = draftVisibleColumnKeys.includes(column.key);
              return (
                <label key={column.key} className="usage-column-option">
                  <Checkbox checked={checked} disabled={checked && draftVisibleColumnKeys.length === 1} onChange={() => toggleDraftColumn(column.key)} />
                  <span>{t(column.labelKey)}</span>
                </label>
              );
            })}
          </div>
          <div className="usage-column-dialog-footer">
            <div className="usage-column-dialog-meta">
              <span>
                {t('usage.events.columnsSelected', {
                  selected: draftVisibleColumnKeys.length,
                  total: EVENT_COLUMNS.length,
                })}
              </span>
              <button
                type="button"
                className="link-button muted usage-column-select-all"
                onClick={resetVisibleColumns}
              >
                {t('usage.events.selectAllColumns')}
              </button>
            </div>
            <div className="usage-column-dialog-actions">
              <button
                type="button"
                className="secondary-button"
                onClick={() => setColumnSettingsOpen(false)}
              >
                {t('common.cancel')}
              </button>
              <button
                type="button"
                className="primary-button"
                onClick={applyColumnSettings}
              >
                {t('usage.events.applyColumns')}
              </button>
            </div>
          </div>
        </Dialog>
      ) : null}

      {activeSelectedRecord ? (
        <UsageEventDetailDrawer
          record={activeSelectedRecord}
          speedMode={speedMode}
          noRemarkLabel={noRemarkLabel}
          hasPrev={selectedIndex > 0}
          hasNext={selectedIndex >= 0 && selectedIndex < visibleItems.length - 1}
          onPrev={() => {
            if (selectedIndex > 0) setSelectedRecord(visibleItems[selectedIndex - 1]);
          }}
          onNext={() => {
            if (selectedIndex >= 0 && selectedIndex < visibleItems.length - 1) {
              setSelectedRecord(visibleItems[selectedIndex + 1]);
            }
          }}
          onCopyError={(detail) => void copyError(detail)}
          onCopyJson={() => void copyRecordJson(activeSelectedRecord)}
          onClose={() => setSelectedRecord(null)}
        />
      ) : null}
    </section>
  );
}

function UsageEventDetailDrawer({
  record,
  speedMode,
  noRemarkLabel,
  hasPrev,
  hasNext,
  onPrev,
  onNext,
  onCopyError,
  onCopyJson,
  onClose,
}: {
  record: UsageRecord;
  speedMode: GenerationSpeedMode;
  noRemarkLabel: string;
  hasPrev: boolean;
  hasNext: boolean;
  onPrev: () => void;
  onNext: () => void;
  onCopyError: (detail: string) => void;
  onCopyJson: () => void;
  onClose: () => void;
}) {
  const { t, formatDate } = useI18n();
  const privacy = usePrivacyMask();
  const state = record.canceled ? 'canceled' : record.failed ? 'failed' : 'success';
  const model = usageModelDetails(record.model, record.alias, record.response_model, record.reasoning_effort);
  const provider = usageProviderDetails(record.provider, record.auth_type);
  const errorDetail = usageResultDetail(record);
  const speedText = record.failed || record.canceled
    ? '—'
    : formatGenerationSpeed({
        outputTokens: record.tokens.output_tokens,
        latencyMs: record.latency_ms,
        ttftMs: record.ttft_ms,
        mode: speedMode,
      });
  const costText = record.cost
    ? new Intl.NumberFormat(getCurrentLocale(), {
        style: 'currency',
        currency: 'USD',
        currencyDisplay: 'narrowSymbol',
        minimumFractionDigits: 2,
        maximumFractionDigits: 6,
      }).format(record.cost.total)
    : t('usage.cost.unpriced');

  return (
    <Dialog
      className="config-dialog usage-event-drawer"
      backdropClassName="usage-event-drawer-backdrop"
      labelledBy="usage-event-drawer-title"
      onClose={onClose}
      dismissOnBackdrop
    >
      <div className="usage-event-drawer-header">
        <div className="usage-event-drawer-title-group">
          <div className="usage-event-drawer-heading-row">
            <h2 id="usage-event-drawer-title">{t('ui.phase3.eventDetailTitle')}</h2>
            <span className={`usage-result ${state}`}>
              <span className="usage-result-dot" />
              {t(`usage.result.${state}`)}
            </span>
          </div>
          <small>{formatDate(record.timestamp)}</small>
        </div>
        <div className="usage-event-drawer-controls">
          <IconButton
            size="sm"
            disabled={!hasPrev}
            onClick={onPrev}
            title={t('ui.phase3.eventPrev')}
            aria-label={t('ui.phase3.eventPrev')}
          >
            <ChevronUp size={15} aria-hidden="true" />
          </IconButton>
          <IconButton
            size="sm"
            disabled={!hasNext}
            onClick={onNext}
            title={t('ui.phase3.eventNext')}
            aria-label={t('ui.phase3.eventNext')}
          >
            <ChevronDown size={15} aria-hidden="true" />
          </IconButton>
          <Button
            variant="secondary"
            size="sm"
            onClick={onCopyJson}
            icon={<Copy size={13} aria-hidden="true" />}
          >
            <span>{t('ui.phase3.eventCopyJson')}</span>
          </Button>
          <IconButton
            size="sm"
            onClick={onClose}
            title={t('common.close')}
            aria-label={t('common.close')}
          >
            <X size={16} aria-hidden="true" />
          </IconButton>
        </div>
      </div>

      <div className="usage-event-drawer-body">
        {errorDetail ? (
          <section className="usage-event-drawer-error">
            <div className="usage-event-drawer-section-head">
              <strong>{t('ui.phase3.eventSectionError')}</strong>
              <CopyErrorButton detail={errorDetail} onCopy={onCopyError} />
            </div>
            <pre>{privacy.text(errorDetail)}</pre>
          </section>
        ) : null}

        <section className="surface-sunken usage-event-drawer-section">
          <h3>{t('ui.phase3.eventSectionRouting')}</h3>
          <dl className="usage-event-drawer-dl">
            <div>
              <dt>{t('usage.model.request')}</dt>
              <dd><code>{model.requested || '—'}</code></dd>
            </div>
            {model.showResolved ? (
              <div>
                <dt>{t('usage.model.upstream')}</dt>
                <dd><code>{model.resolved}</code></dd>
              </div>
            ) : null}
            {record.response_model ? (
              <div>
                <dt>{t('usage.model.response')}</dt>
                <dd>
                  <code>{record.response_model}</code>
                  {model.mismatch ? <span className="usage-model-mismatch">{t('usage.model.mismatch')}</span> : null}
                </dd>
              </div>
            ) : null}
            <div>
              <dt>{t('usage.column.provider')}</dt>
              <dd>{provider.name} · {provider.access || t('usage.provider.unknownAccess')}</dd>
            </div>
            <div>
              <dt>{t('usage.column.source')}</dt>
              <dd>{privacy.text(record.source_display || record.source || '—')}</dd>
            </div>
            <div>
              <dt>{t('usage.column.key')}</dt>
              <dd>{record.api_key_display || '—'} ({privacy.text(record.api_key_remark) || noRemarkLabel})</dd>
            </div>
            <div>
              <dt>{t('usage.column.request')}</dt>
              <dd><code>{record.endpoint || '—'}</code></dd>
            </div>
            <div>
              <dt>{t('ui.phase3.eventRequestId')}</dt>
              <dd><code>{record.request_id || record.id || '—'}</code></dd>
            </div>
            {record.client_agent ? (
              <div>
                <dt>{t('ui.phase3.eventClientAgent')}</dt>
                <dd>{record.client_agent}</dd>
              </div>
            ) : null}
          </dl>
        </section>

        <section className="surface-sunken usage-event-drawer-section">
          <h3>{t('ui.phase3.eventSectionTiming')}</h3>
          <dl className="usage-event-drawer-dl usage-event-drawer-dl--grid">
            <div>
              <dt>{t('usage.latency.elapsed')}</dt>
              <dd><strong>{compactDuration(record.latency_ms)}</strong>{` (${record.latency_ms}ms)`}</dd>
            </div>
            <div>
              <dt>{t('usage.latency.ttft')}</dt>
              <dd><strong>{record.ttft_ms == null ? '—' : compactDuration(record.ttft_ms)}</strong></dd>
            </div>
            <div>
              <dt>{t('usage.column.speed')}</dt>
              <dd><strong>{speedText}</strong></dd>
            </div>
            <div>
              <dt>{t('usage.column.effort')}</dt>
              <dd>{model.effort || 'auto'}</dd>
            </div>
            {record.service_tier || record.response_service_tier ? (
              <div>
                <dt>{t('ui.phase3.eventServiceTier')}</dt>
                <dd>{[record.service_tier, record.response_service_tier].filter(Boolean).join(' → ')}</dd>
              </div>
            ) : null}
          </dl>
        </section>

        <section className="surface-sunken usage-event-drawer-section">
          <h3>{t('ui.phase3.eventSectionTokens')}</h3>
          <dl className="usage-event-drawer-dl usage-event-drawer-dl--grid">
            <div>
              <dt>{t('usage.column.tokens')}</dt>
              <dd><strong>{record.tokens.total_tokens.toLocaleString()}</strong></dd>
            </div>
            <div>
              <dt>{t('usage.column.cost')}</dt>
              <dd><strong>{costText}</strong>{record.cost?.pricing_model ? ` (${record.cost.pricing_model})` : ''}</dd>
            </div>
            <div>
              <dt>{t('usage.column.input')}</dt>
              <dd>{record.tokens.input_tokens.toLocaleString()}</dd>
            </div>
            <div>
              <dt>{t('usage.column.output')}</dt>
              <dd>{record.tokens.output_tokens.toLocaleString()}</dd>
            </div>
            <div>
              <dt>{t('usage.column.reasoning')}</dt>
              <dd>{record.tokens.reasoning_tokens.toLocaleString()}</dd>
            </div>
            <div>
              <dt>{t('usage.token.cacheRead')}</dt>
              <dd>
                {record.tokens.cache_read_tokens.toLocaleString()} ({formatCacheReadRate({ inputTokens: record.tokens.input_tokens, cacheReadTokens: record.tokens.cache_read_tokens })})
              </dd>
            </div>
            <div>
              <dt>{t('usage.token.cacheCreation')}</dt>
              <dd>{record.tokens.cache_creation_tokens.toLocaleString()}</dd>
            </div>
          </dl>
        </section>
      </div>
    </Dialog>
  );
}

function UsageEmpty() {
  const { t } = useI18n();
  return <EmptyState className="usage-empty" icon={<TriangleAlert size={18} />}>{t('usage.empty')}</EmptyState>;
}
