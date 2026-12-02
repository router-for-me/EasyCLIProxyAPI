import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import {
  Activity,
  Calendar,
  Check,
  Clock3,
  Coins,
  Copy,
  DollarSign,
  Layers,
  List,
  LoaderCircle,
  LogIn,
  RefreshCw,
  Settings2,
  ShieldCheck,
  SlidersHorizontal,
  Trash2,
  TrendingUp,
  X,
} from 'lucide-react';
import { useI18n } from '../i18n';
import { usePrivacyMask } from '../privacy';
import { authFileHealth, normalizeAuthFileCooldowns } from '../services/authFileHealth';
import { requestRateColor } from '../services/authFileRequests';
import {
  authFileIdentities,
  authFileName,
  isOAuthCredentialFile,
  isRuntimeOnlyAuthFile,
  normalizeAuthFileTags,
  parseAuthFilePriority,
} from '../services/authFiles';
import {
  formatCompactUsageCount,
  formatWindowTimeRange,
  formatWindowUsd,
  inferQuotaWindowDefinition,
  loadCredentialHistoryUsage,
  loadCredentialQuotaWindowUsage,
  type CredentialHistoryUsageSummary,
  type QuotaWindowDefinition,
  type QuotaWindowUsageEntry,
  type WindowUsageMetrics,
} from '../services/credentialWindowUsage';
import { formatDate, readBoolean, readNumber, readString } from '../services/managementApi';
import { canResetQuota, hasPendingClaudeReset } from '../services/quotaActions';
import {
  formatQuotaTimestamp,
  quotaProviderForFile,
  type AuthFile,
  type QuotaState,
} from '../services/quotaService';
import { formatQuotaReset, quotaResetInstant, useQuotaClock } from '../services/quotaTime';
import { AuthFileHealthStatus } from './AuthFileHealthStatus';
import { AuthFileRequestStatus } from './AuthFileRequestStatus';
import { Dialog } from './Dialog';
import { ResetCreditExpiries } from './ResetCreditExpiries';
import { Switch } from './Switch';
import './AuthFileDetailDrawer.css';

export type AuthFileDetailTab = 'quota' | 'overview' | 'models' | 'diagnostics';

type AuthFileDetailDrawerProps = {
  id: string;
  file: AuthFile;
  providerLabel: string;
  iconNode: ReactNode;
  quota: QuotaState;
  quotaTimestamp?: ReactNode;
  initialTab?: AuthFileDetailTab;
  initialHistory?: CredentialHistoryUsageSummary | null;
  initialWindows?: ReadonlyMap<number, QuotaWindowUsageEntry>;
  receivedAtMs: number;
  observedAt?: string;
  busy: boolean;
  copied: boolean;
  needsSignIn: boolean;
  signingIn: boolean;
  canSignIn: boolean;
  resettingCooldown: boolean;
  onClose: () => void;
  onRefreshQuota: () => void;
  onResetQuota?: () => void;
  onRefreshToken?: () => void;
  onResetCooldown?: () => void;
  onSignIn?: () => void;
  onCancelSignIn?: () => void;
  onSettings?: () => void;
  onModels?: () => void;
  onExclusions?: () => void;
  onCopy: () => void;
  onDelete?: () => void;
  onToggle?: () => void;
};

function WindowKindIcon({ kind }: { kind: QuotaWindowDefinition['kind'] }) {
  switch (kind) {
    case 'five_hour':
    case 'daily':
      return <Clock3 size={16} aria-hidden="true" />;
    case 'weekly':
    case 'monthly':
      return <Calendar size={16} aria-hidden="true" />;
    case 'other':
    default:
      return <Coins size={16} aria-hidden="true" />;
  }
}

function WindowUsageColumn({
  title,
  subtitle,
  metrics,
  emptyLabel,
}: {
  title: string;
  subtitle: string;
  metrics: WindowUsageMetrics | null;
  emptyLabel: string;
}) {
  const { t, formatNumber } = useI18n();
  const hasData = Boolean(
    metrics && (metrics.matched || metrics.totalRequests > 0 || metrics.totalTokens > 0 || metrics.estimatedCost > 0),
  );
  const rateText = metrics?.successRate !== null && metrics?.successRate !== undefined
    ? `${metrics.successRate.toFixed(1)}%`
    : '—';

  return (
    <div className="cred-quota-col">
      <div className="cred-quota-col-head">
        <strong>{title}</strong>
        <small>{subtitle || '—'}</small>
      </div>
      {hasData && metrics ? (
        <div className="cred-quota-col-metrics">
          <div className="cred-quota-metric-row">
            <span className="cred-quota-metric-icon blue" aria-hidden="true"><Activity size={13} /></span>
            <span>{t('ui.credQuota.metricRequests')}</span>
            <strong title={formatNumber(metrics.totalRequests)}>{formatCompactUsageCount(metrics.totalRequests)}</strong>
          </div>
          <div className="cred-quota-metric-row">
            <span className="cred-quota-metric-icon teal" aria-hidden="true"><Coins size={13} /></span>
            <span>{t('ui.credQuota.metricTokens')}</span>
            <strong title={formatNumber(metrics.totalTokens)}>{formatCompactUsageCount(metrics.totalTokens)}</strong>
          </div>
          <div className="cred-quota-metric-row">
            <span className="cred-quota-metric-icon amber" aria-hidden="true"><DollarSign size={13} /></span>
            <span>{t('ui.credQuota.metricCost')}</span>
            <strong>{formatWindowUsd(metrics.estimatedCost)}</strong>
          </div>
          <div className="cred-quota-metric-row">
            <span className="cred-quota-metric-icon green" aria-hidden="true"><Check size={13} /></span>
            <span>{t('ui.credQuota.metricSuccessRate')}</span>
            <strong>{rateText}</strong>
          </div>
        </div>
      ) : (
        <div className="cred-quota-col-empty">{emptyLabel}</div>
      )}
    </div>
  );
}

function QuotaWindowUsageCard({
  entry,
  locale,
  nowMs,
}: {
  entry: QuotaWindowUsageEntry;
  locale: string;
  nowMs: number;
}) {
  const { t, formatNumber } = useI18n();
  const { definition, current, previous, previousPeriod, forecast } = entry;
  const percent = definition.remainingPercent;
  const tone = percent === null ? 'unknown' : percent <= 10 ? 'low' : percent <= 30 ? 'medium' : 'high';
  const resetDisplay = formatQuotaReset(definition.resetAtMs, definition.resetText, locale as never, nowMs);
  const isNonWindow = definition.windowMode === 'non_window';

  const prevSubtitle = previous
    ? formatWindowTimeRange(previous.fromMs, previous.toMs, locale)
    : definition.cycleStartMs && definition.durationSeconds
      ? formatWindowTimeRange(definition.cycleStartMs - definition.durationSeconds * 1000, definition.cycleStartMs, locale)
      : '—';
  const currSubtitle = definition.windowMode === 'fixed' && definition.cycleStartMs && definition.cycleEndMs
    ? formatWindowTimeRange(definition.cycleStartMs, definition.cycleEndMs, locale)
    : current
      ? formatWindowTimeRange(current.fromMs, current.toMs, locale)
      : '—';
  const forecastSubtitle = forecast?.basis === 'quota'
    ? t('ui.credQuota.forecastBasisQuota')
    : forecast?.basis === 'previous'
      ? t('ui.credQuota.forecastBasisPrevious')
      : '—';

  return (
    <article
      className={`cred-quota-window-card ${tone}`}
      style={percent === null ? undefined : { '--quota-color': requestRateColor(percent / 100) } as CSSProperties}
    >
      <header className="cred-quota-window-head">
        <div className="cred-quota-window-title-wrap">
          <span className="cred-quota-window-icon">
            {definition.semanticGroup === 'model' ? <Layers size={16} aria-hidden="true" /> : <WindowKindIcon kind={definition.kind} />}
          </span>
          <div className="cred-quota-window-titles">
            {definition.groupLabel ? <small className="cred-quota-group-tag">{definition.groupLabel}</small> : null}
            <div className="cred-quota-title-line">
              <strong>{definition.groupLabel ? definition.windowTitle : definition.label}</strong>
              {resetDisplay ? (
                <span className="cred-quota-reset-pill">
                  {t('ui.credQuota.resetAtBadge', { time: resetDisplay })}
                </span>
              ) : null}
            </div>
            {definition.detail ? <small className="cred-quota-window-detail">{definition.detail}</small> : null}
          </div>
        </div>
        <div className="cred-quota-remaining-box">
          <span>{t('ui.credQuota.remainingLabel')}</span>
          <strong>
            {definition.quotaAvailable
              ? t('quota.service.antigravity.available')
              : percent === null
                ? '—'
                : `${Math.round(percent)}%`}
          </strong>
        </div>
      </header>

      <div
        className="cred-quota-window-bar"
        role={percent === null ? undefined : 'progressbar'}
        aria-label={definition.label}
        aria-valuemin={percent === null ? undefined : 0}
        aria-valuemax={percent === null ? undefined : 100}
        aria-valuenow={percent ?? undefined}
      >
        {percent !== null ? <span style={{ width: `${percent}%` }} /> : null}
      </div>

      {!isNonWindow ? (
        <div className="cred-quota-compare-grid">
          <WindowUsageColumn
            title={t(previousPeriod === 'previous_equal_range' ? 'ui.credQuota.prevEqualRangeTitle' : 'ui.credQuota.prevWindowTitle')}
            subtitle={prevSubtitle}
            metrics={previous}
            emptyLabel={t('ui.credQuota.windowEmpty')}
          />
          <WindowUsageColumn
            title={t('ui.credQuota.currWindowTitle')}
            subtitle={currSubtitle}
            metrics={current}
            emptyLabel={t('ui.credQuota.windowEmpty')}
          />
          <div className="cred-quota-col forecast">
            <div className="cred-quota-col-head">
              <strong>
                <TrendingUp size={14} aria-hidden="true" />
                {t('ui.credQuota.forecastTitle')}
              </strong>
              <small>{forecastSubtitle}</small>
            </div>
            {forecast ? (
              <div className="cred-quota-col-metrics">
                <div className="cred-quota-metric-row">
                  <span className="cred-quota-metric-icon blue" aria-hidden="true"><Activity size={13} /></span>
                  <span>{t('ui.credQuota.forecastRequests')}</span>
                  <strong title={formatNumber(forecast.requests)}>{formatCompactUsageCount(forecast.requests)}</strong>
                </div>
                <div className="cred-quota-metric-row">
                  <span className="cred-quota-metric-icon teal" aria-hidden="true"><Coins size={13} /></span>
                  <span>{t('ui.credQuota.forecastTokens')}</span>
                  <strong title={formatNumber(forecast.tokens)}>{formatCompactUsageCount(forecast.tokens)}</strong>
                </div>
                <div className="cred-quota-metric-row">
                  <span className="cred-quota-metric-icon amber" aria-hidden="true"><DollarSign size={13} /></span>
                  <span>{t('ui.credQuota.forecastCost')}</span>
                  <strong>{formatWindowUsd(forecast.cost)}</strong>
                </div>
                <div className="cred-quota-forecast-note">{t('ui.credQuota.forecastNoRate')}</div>
              </div>
            ) : (
              <div className="cred-quota-col-empty">{t('ui.credQuota.forecastUnavailable')}</div>
            )}
          </div>
        </div>
      ) : null}
    </article>
  );
}

export function AuthFileDetailDrawer({
  id,
  file,
  providerLabel,
  iconNode,
  quota,
  quotaTimestamp,
  initialTab,
  initialHistory,
  initialWindows,
  receivedAtMs,
  observedAt,
  busy,
  copied,
  needsSignIn,
  signingIn,
  canSignIn,
  resettingCooldown,
  onClose,
  onRefreshQuota,
  onResetQuota,
  onRefreshToken,
  onResetCooldown,
  onSignIn,
  onCancelSignIn,
  onSettings,
  onModels,
  onExclusions,
  onCopy,
  onDelete,
  onToggle,
}: AuthFileDetailDrawerProps) {
  const { locale, t, formatNumber } = useI18n();
  const privacy = usePrivacyMask();
  const now = useQuotaClock() + (quota.serverTimeOffsetMs ?? 0);
  const quotaProvider = quotaProviderForFile(file);
  const defaultTab: AuthFileDetailTab = initialTab ?? (quotaProvider ? 'quota' : 'overview');
  const [activeTab, setActiveTab] = useState<AuthFileDetailTab>(defaultTab);
  const [history, setHistory] = useState<CredentialHistoryUsageSummary | null>(initialHistory ?? null);
  const [windowEntries, setWindowEntries] = useState<Map<number, QuotaWindowUsageEntry>>(
    () => new Map(initialWindows ?? []),
  );
  const [usageRefreshing, setUsageRefreshing] = useState(false);
  const autoFetchedRef = useRef<string>('');

  const rawName = authFileName(file);
  const identities = authFileIdentities(file);
  const displayName = privacy.text(rawName, identities);
  const identity = privacy.text(readString(file, 'email', 'project_id', 'label'), identities);
  const note = privacy.text(readString(file, 'note'), identities);
  const disabled = readBoolean(file, 'disabled');
  const oauth = isOAuthCredentialFile(file);
  const runtimeOnly = isRuntimeOnlyAuthFile(file);
  const priority = parseAuthFilePriority(file.priority) ?? 0;
  const plan = quota.plan || readString(file, 'plan_type', 'plan');
  const expiry = quota.status === 'success' ? quota.subscriptionActiveUntil : readString(file, 'subscription_active_until');
  const expiryMs = quotaResetInstant(expiry);
  const health = authFileHealth(file);
  const cooldownSnapshot = normalizeAuthFileCooldowns(file.cooldowns, receivedAtMs, observedAt);
  const hasCooldown = Boolean(cooldownSnapshot?.records?.length);
  const statusLabel = needsSignIn ? t('authFiles.signIn.required')
    : hasCooldown && !health.disabled ? t('authFiles.list.cooling')
      : health.label === 'authFiles.health.active' ? t('authFiles.list.available')
        : health.suspension !== undefined ? t('authFiles.status.disabled') : t(health.label);
  const statusTone = needsSignIn ? 'error' : hasCooldown && !health.disabled ? 'warning' : health.tone;
  const excludedModels = Array.isArray(file.excluded_models)
    ? file.excluded_models.filter((item): item is string => typeof item === 'string' && item.trim().length > 0)
    : [];
  const tags = normalizeAuthFileTags(file.tags);

  useEffect(() => {
    if (initialTab) setActiveTab(initialTab);
  }, [initialTab]);

  useEffect(() => {
    if (
      quotaProvider
      && !disabled
      && quota.status === 'idle'
      && autoFetchedRef.current !== rawName
    ) {
      autoFetchedRef.current = rawName;
      onRefreshQuota();
    }
  }, [disabled, onRefreshQuota, quota.status, quotaProvider, rawName]);

  const loadDetailedUsage = async (force = false) => {
    setUsageRefreshing(true);
    try {
      const [nextHistory, nextWindows] = await Promise.all([
        loadCredentialHistoryUsage(file, force),
        quota.status === 'success'
          ? loadCredentialQuotaWindowUsage(file, quota, { includePrevious: true, force })
          : Promise.resolve(new Map<number, QuotaWindowUsageEntry>()),
      ]);
      if (nextHistory) setHistory(nextHistory);
      setWindowEntries(nextWindows);
    } finally {
      setUsageRefreshing(false);
    }
  };

  useEffect(() => {
    let active = true;
    void (async () => {
      const [nextHistory, nextWindows] = await Promise.all([
        loadCredentialHistoryUsage(file, false),
        quota.status === 'success'
          ? loadCredentialQuotaWindowUsage(file, quota, { includePrevious: true, force: false })
          : Promise.resolve(new Map<number, QuotaWindowUsageEntry>()),
      ]);
      if (!active) return;
      if (nextHistory) setHistory(nextHistory);
      setWindowEntries(nextWindows);
    })();
    return () => {
      active = false;
    };
  }, [quota.fetchedAt, quota.status, rawName]);

  const resolvedEntries = useMemo(() => {
    if (quota.status !== 'success') return [];
    return quota.rows.map((row, index) => {
      const existing = windowEntries.get(index) ?? initialWindows?.get(index);
      if (existing) return existing;
      return {
        definition: inferQuotaWindowDefinition(row, index, quotaProvider, now),
        current: null,
        previous: null,
        previousPeriod: null,
        forecast: null,
      } satisfies QuotaWindowUsageEntry;
    });
  }, [initialWindows, now, quota.rows, quota.status, quotaProvider, windowEntries]);

  const standardWindows = resolvedEntries.filter((item) => item.definition.semanticGroup === 'standard');
  const modelWindows = resolvedEntries.filter((item) => item.definition.semanticGroup === 'model');
  const otherWindows = resolvedEntries.filter((item) => item.definition.semanticGroup === 'other');

  const historyRangeText = history?.firstSeenMs && history?.lastSeenMs
    ? formatWindowTimeRange(history.firstSeenMs, history.lastSeenMs, locale)
    : t('ui.credQuota.timeRangeEmpty');

  const showReset = Boolean(onResetQuota && ((quota.resetCredits ?? 0) > 0 || hasPendingClaudeReset(file)));
  const CopyIcon = copied ? Check : Copy;
  const settingsDisabled = busy || resettingCooldown || !oauth;
  const toggleTitle = t(oauth ? disabled ? 'common.enable' : 'common.disable' : 'authFiles.fileOnly');

  const tabs: Array<{ key: AuthFileDetailTab; label: string }> = [
    ...(quotaProvider ? [{ key: 'quota' as const, label: t('ui.credQuota.tabQuota') }] : []),
    { key: 'overview', label: t('ui.credQuota.tabOverview') },
    ...(onModels || onExclusions || excludedModels.length > 0 ? [{ key: 'models' as const, label: t('ui.credQuota.tabModels') }] : []),
    { key: 'diagnostics', label: t('ui.credQuota.tabDiagnostics') },
  ];

  return (
    <Dialog
      id={id}
      className="config-dialog auth-file-detail-drawer"
      backdropClassName="auth-file-detail-drawer-backdrop"
      labelledBy={`${id}-title`}
      onClose={onClose}
      dismissOnBackdrop
    >
      <header className="auth-drawer-header">
        <div className="auth-drawer-identity">
          <div className="auth-drawer-logo">{iconNode}</div>
          <div className="auth-drawer-title-group">
            <div className="auth-drawer-title-row">
              <h2 id={`${id}-title`} title={identity || displayName}>{identity || displayName}</h2>
              <span className={`auth-status-badge ${statusTone}`}>{statusLabel}</span>
            </div>
            <div className="auth-drawer-subline">
              <span>{providerLabel}</span>
              {plan ? <span>· {plan}</span> : null}
              <span>· {t('authFiles.priority.button', { priority })}</span>
              <button
                type="button"
                className="auth-drawer-copy-chip"
                onClick={onCopy}
                title={t('authFiles.copyName')}
              >
                <span>{displayName}</span>
                <CopyIcon size={12} aria-hidden="true" />
              </button>
            </div>
          </div>
        </div>
        <button
          type="button"
          className="icon-button quiet"
          onClick={onClose}
          title={t('common.close')}
          aria-label={t('common.close')}
        >
          <X size={18} aria-hidden="true" />
        </button>
      </header>

      <div className="auth-drawer-tabs" role="tablist" aria-label={identity || displayName}>
        {tabs.map((tab) => (
          <button
            key={tab.key}
            type="button"
            role="tab"
            aria-selected={activeTab === tab.key}
            className={`auth-drawer-tab${activeTab === tab.key ? ' is-active' : ''}`}
            onClick={() => setActiveTab(tab.key)}
          >
            {tab.label}
          </button>
        ))}
      </div>

      <div className="auth-drawer-body">
        {activeTab === 'quota' && quotaProvider ? (
          <div className="auth-drawer-stack">
            <section className="auth-drawer-section">
              <div className="auth-drawer-section-head">
                <div>
                  <h3>{t('ui.credQuota.totalUsageTitle')}</h3>
                  <small>{t('ui.credQuota.timeRangeLabel')}：{historyRangeText}</small>
                </div>
                <button
                  type="button"
                  className="secondary-button tiny-button"
                  disabled={usageRefreshing}
                  onClick={() => void loadDetailedUsage(true)}
                >
                  <RefreshCw size={12} className={usageRefreshing ? 'spin' : ''} aria-hidden="true" />
                  {t('ui.credQuota.refreshUsage')}
                </button>
              </div>
              <div className="cred-quota-summary-grid">
                <div className="cred-quota-summary-card">
                  <span><Activity size={13} aria-hidden="true" />{t('ui.credQuota.metricRequests')}</span>
                  <strong title={history ? formatNumber(history.totalRequests) : undefined}>
                    {history ? formatCompactUsageCount(history.totalRequests) : '—'}
                  </strong>
                </div>
                <div className="cred-quota-summary-card">
                  <span><Coins size={13} aria-hidden="true" />{t('ui.credQuota.metricTokens')}</span>
                  <strong title={history ? formatNumber(history.totalTokens) : undefined}>
                    {history ? formatCompactUsageCount(history.totalTokens) : '—'}
                  </strong>
                </div>
                <div className="cred-quota-summary-card">
                  <span><DollarSign size={13} aria-hidden="true" />{t('ui.credQuota.metricCost')}</span>
                  <strong>{history ? formatWindowUsd(history.estimatedCost) : '—'}</strong>
                </div>
                <div className="cred-quota-summary-card">
                  <span><Check size={13} aria-hidden="true" />{t('ui.credQuota.metricSuccessRate')}</span>
                  <strong>
                    {history?.successRate !== null && history?.successRate !== undefined
                      ? `${history.successRate.toFixed(2)}%`
                      : '—'}
                  </strong>
                </div>
              </div>
            </section>

            {quota.status === 'loading' ? (
              <div className="auth-drawer-state">
                <LoaderCircle size={18} className="spin" aria-hidden="true" />
                <span>{t('authFiles.quota.loading')}</span>
              </div>
            ) : quota.status === 'idle' ? (
              <div className="auth-drawer-state">
                <span>{t('quota.notFetched')}</span>
                <button
                  type="button"
                  className="secondary-button small-button"
                  disabled={disabled || busy}
                  onClick={onRefreshQuota}
                >
                  <RefreshCw size={14} aria-hidden="true" />
                  {t('ui.credQuota.fetchQuotaNow')}
                </button>
              </div>
            ) : quota.status === 'error' ? (
              <div className="auth-drawer-error">
                <strong>{t('authFiles.quota.failed')}</strong>
                {quota.error ? <small>{privacy.text(quota.error)}</small> : null}
              </div>
            ) : (
              <>
                {quotaTimestamp}
                {standardWindows.length > 0 ? (
                  <section className="auth-drawer-section">
                    <div className="auth-drawer-section-head">
                      <div>
                        <h3>{t('ui.credQuota.standardGroupTitle')}</h3>
                        <small>{t('ui.credQuota.standardGroupDesc')}</small>
                      </div>
                    </div>
                    <div className="cred-quota-card-list">
                      {standardWindows.map((entry) => (
                        <QuotaWindowUsageCard
                          key={`${entry.definition.label}-${entry.definition.rowIndex}`}
                          entry={entry}
                          locale={locale}
                          nowMs={now}
                        />
                      ))}
                    </div>
                  </section>
                ) : null}

                {modelWindows.length > 0 ? (
                  <section className="auth-drawer-section">
                    <div className="auth-drawer-section-head">
                      <div>
                        <h3>{t('ui.credQuota.modelGroupTitle')}</h3>
                        <small>{t('ui.credQuota.modelGroupDesc')}</small>
                      </div>
                    </div>
                    <div className="cred-quota-card-list">
                      {modelWindows.map((entry) => (
                        <QuotaWindowUsageCard
                          key={`${entry.definition.label}-${entry.definition.rowIndex}`}
                          entry={entry}
                          locale={locale}
                          nowMs={now}
                        />
                      ))}
                    </div>
                  </section>
                ) : null}

                {otherWindows.length > 0 ? (
                  <section className="auth-drawer-section">
                    <div className="auth-drawer-section-head">
                      <div>
                        <h3>{t('ui.credQuota.otherGroupTitle')}</h3>
                        <small>{t('ui.credQuota.otherGroupDesc')}</small>
                      </div>
                    </div>
                    <div className="cred-quota-card-list">
                      {otherWindows.map((entry) => (
                        <QuotaWindowUsageCard
                          key={`${entry.definition.label}-${entry.definition.rowIndex}`}
                          entry={entry}
                          locale={locale}
                          nowMs={now}
                        />
                      ))}
                    </div>
                  </section>
                ) : null}

                {resolvedEntries.length === 0 ? (
                  <div className="auth-drawer-state">
                    <span>{t('authFiles.quota.empty')}</span>
                  </div>
                ) : null}

                {showReset || quota.creditBalance !== undefined || quota.creditsUnlimited ? (
                  <section className="auth-drawer-section auth-drawer-reset-box">
                    <div className="auth-drawer-section-head">
                      <div>
                        <h3>{t('quota.reset')}</h3>
                        {quota.creditsUnlimited || quota.creditBalance !== undefined ? (
                          <small>
                            {t('quota.creditBalance')}：{quota.creditsUnlimited ? t('quota.creditUnlimited') : quota.creditBalance}
                          </small>
                        ) : null}
                      </div>
                      {showReset && onResetQuota ? (
                        <button
                          type="button"
                          className="secondary-button small-button"
                          disabled={disabled || busy || !canResetQuota(file, quota)}
                          onClick={onResetQuota}
                        >
                          {t(hasPendingClaudeReset(file) ? 'quota.claude.retry' : 'quota.reset')}
                        </button>
                      ) : null}
                    </div>
                    <ResetCreditExpiries quota={quota} />
                  </section>
                ) : null}
              </>
            )}
          </div>
        ) : null}

        {activeTab === 'overview' ? (
          <div className="auth-drawer-stack">
            <section className="auth-drawer-section auth-drawer-card">
              <div className="auth-drawer-section-head">
                <h3>{t('authFiles.list.recent')}</h3>
              </div>
              <AuthFileRequestStatus file={file} summary />
            </section>

            <section className="auth-drawer-section auth-drawer-card">
              <div className="auth-drawer-section-head">
                <h3>{t('ui.credQuota.overviewMetaTitle')}</h3>
                {oauth && onRefreshToken ? (
                  <button
                    type="button"
                    className="secondary-button tiny-button"
                    disabled={busy || disabled || resettingCooldown}
                    onClick={onRefreshToken}
                  >
                    <RefreshCw size={12} aria-hidden="true" />
                    {t('authFiles.operations.refresh')}
                  </button>
                ) : null}
              </div>
              <dl className="auth-drawer-meta-grid">
                <div>
                  <dt>{t('authFiles.list.credential')}</dt>
                  <dd title={displayName}>{displayName}</dd>
                </div>
                <div>
                  <dt>{t('authFiles.models.provider')}</dt>
                  <dd>{providerLabel}</dd>
                </div>
                <div>
                  <dt>{t('authFiles.list.plan')}</dt>
                  <dd>{plan || '—'}</dd>
                </div>
                <div>
                  <dt>{t('authFiles.list.status')}</dt>
                  <dd>{statusLabel} · {t('authFiles.priority.button', { priority })}</dd>
                </div>
                {expiryMs !== undefined ? (
                  <div>
                    <dt>{t('quota.subscriptionExpiry', { time: '' }).replace(/[:：\s]+$/, '') || t('authFiles.list.plan')}</dt>
                    <dd>{formatQuotaTimestamp(expiry, locale)}</dd>
                  </div>
                ) : null}
                <div>
                  <dt>{t('authFiles.list.size')}</dt>
                  <dd>{readNumber(file, 'size') === null ? t('authFiles.unknownSize') : `${Math.ceil((readNumber(file, 'size') ?? 0) / 1024)} KB`}</dd>
                </div>
                <div>
                  <dt>{t('authFiles.list.updated')}</dt>
                  <dd>{formatDate(file.modtime ?? file.updated_at ?? file.last_refresh)}</dd>
                </div>
                {tags.length > 0 ? (
                  <div>
                    <dt>{t('authFiles.tags.label')}</dt>
                    <dd>{tags.map((tag) => privacy.text(tag, identities)).join(', ')}</dd>
                  </div>
                ) : null}
              </dl>
              {note ? (
                <div className="auth-drawer-note">
                  <span>{t('authFiles.settings.note')}</span>
                  <p>{note}</p>
                </div>
              ) : null}
            </section>
          </div>
        ) : null}

        {activeTab === 'models' ? (
          <div className="auth-drawer-stack">
            <section className="auth-drawer-section auth-drawer-card">
              <div className="auth-drawer-section-head">
                <div>
                  <h3>{t('authFiles.action.models')}</h3>
                  <small>{t('ui.credQuota.modelsTabDesc')}</small>
                </div>
              </div>
              {onModels || onExclusions ? (
                <div className="auth-drawer-model-actions">
                  {onModels ? (
                    <button
                      type="button"
                      className="secondary-button small-button"
                      disabled={busy}
                      onClick={onModels}
                    >
                      <List size={14} aria-hidden="true" />
                      {t('authFiles.action.models')}
                    </button>
                  ) : null}
                  {onExclusions ? (
                    <button
                      type="button"
                      className="secondary-button small-button"
                      disabled={settingsDisabled}
                      onClick={onExclusions}
                    >
                      <SlidersHorizontal size={14} aria-hidden="true" />
                      {t('authFiles.models.excludeButton')}
                    </button>
                  ) : null}
                </div>
              ) : null}
              <div className="auth-drawer-excluded-box">
                <strong>
                  {excludedModels.length > 0
                    ? t('ui.credQuota.excludedCount', { count: excludedModels.length })
                    : t('ui.phase3.excludedModelsEmpty')}
                </strong>
                {excludedModels.length > 0 ? (
                  <div className="auth-drawer-rule-chips">
                    {excludedModels.map((rule) => (
                      <code key={rule}>{rule}</code>
                    ))}
                  </div>
                ) : null}
              </div>
            </section>
          </div>
        ) : null}

        {activeTab === 'diagnostics' ? (
          <div className="auth-drawer-stack">
            {needsSignIn ? (
              <section className="auth-drawer-signin-card">
                <LogIn size={16} aria-hidden="true" />
                <div>
                  <strong>{t('authFiles.signIn.required')}</strong>
                  <p>{signingIn ? t('authFiles.signIn.waiting') : t('authFiles.signIn.hint')}</p>
                </div>
                {signingIn && onCancelSignIn ? (
                  <button type="button" className="secondary-button small-button" onClick={onCancelSignIn}>
                    {t('common.cancel')}
                  </button>
                ) : canSignIn && onSignIn ? (
                  <button type="button" className="primary-button small-button" disabled={busy} onClick={onSignIn}>
                    <LogIn size={14} aria-hidden="true" />
                    {t('authFiles.signIn.action')}
                  </button>
                ) : null}
              </section>
            ) : null}

            <AuthFileHealthStatus
              file={file}
              receivedAtMs={receivedAtMs}
              observedAt={observedAt}
              resetting={resettingCooldown}
              resetDisabled={busy}
              onReset={onResetCooldown}
            />

            {!needsSignIn && !hasCooldown && health.label === 'authFiles.health.active' ? (
              <div className="auth-drawer-healthy-card">
                <ShieldCheck size={18} aria-hidden="true" />
                <span>{t('ui.credQuota.diagnosticsHealthy')}</span>
              </div>
            ) : null}
          </div>
        ) : null}
      </div>

      <footer className="auth-drawer-footer">
        <div className="auth-drawer-footer-left">
          {onSettings ? (
            <button
              type="button"
              className="secondary-button small-button"
              disabled={settingsDisabled}
              onClick={onSettings}
            >
              <Settings2 size={14} aria-hidden="true" />
              {t('authFiles.action.settings')}
            </button>
          ) : null}
          {onDelete ? (
            <button
              type="button"
              className="secondary-button small-button danger"
              disabled={busy || resettingCooldown || runtimeOnly}
              onClick={() => {
                onClose();
                onDelete();
              }}
            >
              <Trash2 size={14} aria-hidden="true" />
              {t('common.delete')}
            </button>
          ) : null}
        </div>
        <div className="auth-drawer-footer-right">
          {quotaProvider ? (
            <button
              type="button"
              className="secondary-button small-button"
              disabled={busy || disabled || quota.status === 'loading'}
              onClick={onRefreshQuota}
            >
              <RefreshCw size={14} className={quota.status === 'loading' ? 'spin' : ''} aria-hidden="true" />
              {t('authFiles.quota.refresh')}
            </button>
          ) : null}
          {onToggle ? (
            <label className="auth-drawer-switch-wrap" title={toggleTitle}>
              <span>{t(disabled ? 'authFiles.status.disabled' : 'authFiles.list.available')}</span>
              <Switch
                size="sm"
                checked={!disabled}
                onChange={onToggle}
                disabled={settingsDisabled}
                aria-label={`${toggleTitle} ${identity || displayName}`}
              />
            </label>
          ) : null}
        </div>
      </footer>
    </Dialog>
  );
}
