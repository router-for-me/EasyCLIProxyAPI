import type { CSSProperties } from 'react';
import { CalendarClock, ChevronDown, CircleAlert, LoaderCircle, RefreshCw } from 'lucide-react';
import { MessageNotice } from '../appNotice';
import { useI18n } from '../i18n';
import { usePrivacyMask } from '../privacy';
import { requestRateColor } from '../services/authFileRequests';
import {
  formatCompactUsageCount,
  formatInlineWindowUsage,
  formatWindowTimeRange,
  formatWindowUsd,
  type QuotaWindowUsageEntry,
} from '../services/credentialWindowUsage';
import { canResetQuota, hasPendingClaudeReset } from '../services/quotaActions';
import { formatQuotaTimestamp, quotaProviderForFile, quotaResetExpiries, type AuthFile, type QuotaState } from '../services/quotaService';
import { formatQuotaReset, useQuotaClock } from '../services/quotaTime';
import { ResetCreditExpiries } from './ResetCreditExpiries';
import './AuthFileQuotaPanel.css';

export function CodexQuotaUpdatedAt({ file, quota }: { file: AuthFile; quota: QuotaState }) {
  const { locale, t } = useI18n();
  if (quota.status !== 'success' || quotaProviderForFile(file) !== 'codex' || typeof quota.fetchedAt !== 'number') return null;
  const date = new Date(quota.fetchedAt);
  if (!Number.isFinite(date.getTime())) return null;
  return (
    <div className="credential-quota-updated">
      {t('ui.credQuota.updatedAt')}{' '}
      <time dateTime={date.toISOString()}>
        {new Intl.DateTimeFormat(locale, {
          year: 'numeric', month: '2-digit', day: '2-digit',
          hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23',
        }).format(date)}
      </time>
    </div>
  );
}

export function AuthFileQuotaPanel({
  quota,
  file,
  disabled,
  onRefresh,
  onReset,
  windowUsage,
  onInspectWindow,
  compact = false,
  dense = false,
}: {
  quota: QuotaState;
  file: AuthFile;
  disabled: boolean;
  onRefresh: () => void;
  onReset?: () => void;
  windowUsage?: ReadonlyMap<number, QuotaWindowUsageEntry>;
  onInspectWindow?: () => void;
  compact?: boolean;
  dense?: boolean;
}) {
  const { locale, t, formatNumber } = useI18n();
  const now = useQuotaClock() + (quota.serverTimeOffsetMs ?? 0);
  const loading = quota.status === 'loading';
  const privacy = usePrivacyMask();
  const name = privacy.credentialName(file);
  const error = privacy.text(quota.error ?? '');
  const compactLayout = compact || dense;
  const indexedRows = quota.rows.map((row, rowIndex) => ({ row, rowIndex }));
  const visibleRows = compactLayout
    ? indexedRows.filter(({ row }, index) => index < 2 || row.kind === 'cloud-credits')
    : indexedRows;
  const hiddenRows = compactLayout
    ? indexedRows.filter(({ row }, index) => index >= 2 && row.kind !== 'cloud-credits')
    : [];
  const showReset = Boolean(onReset && ((quota.resetCredits ?? 0) > 0 || hasPendingClaudeReset(file)));
  const accountCreditsLabel = quota.creditsUnlimited
    ? t('quota.creditUnlimited')
    : quota.creditBalance !== undefined ? quota.creditBalance : '';
  const denseMetadata = dense ? [
    quota.subscriptionActiveUntil ? t('quota.subscriptionExpiry', { time: formatQuotaTimestamp(quota.subscriptionActiveUntil, locale) }) : '',
    accountCreditsLabel ? t('quota.creditBalance') + ': ' + accountCreditsLabel : '',
  ].filter(Boolean).join(' · ') : '';
  const resetExpiries = quotaResetExpiries(quota);

  const renderRow = ({ row, rowIndex }: { row: QuotaState['rows'][number]; rowIndex: number }) => {
    const percent = row.remainingPercent !== null && Number.isFinite(row.remainingPercent)
      ? Math.max(0, Math.min(100, row.remainingPercent))
      : null;
    const reset = formatQuotaReset(row.resetAtMs, row.reset, locale, now);
    const resetText = dense && row.resetAtMs !== undefined && Number.isFinite(row.resetAtMs)
      ? new Intl.DateTimeFormat(locale, { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false }).format(row.resetAtMs)
      : reset;
    const tone = percent === null ? 'unknown' : percent <= 10 ? 'low' : percent <= 30 ? 'medium' : 'high';
    const usageEntry = windowUsage?.get(rowIndex);
    const rawCurrent = usageEntry?.current ?? null;
    const currentMetrics = rawCurrent && (rawCurrent.totalRequests > 0 || rawCurrent.totalTokens > 0 || rawCurrent.estimatedCost > 0)
      ? rawCurrent
      : null;
    const rawForecast = usageEntry?.forecast ?? null;
    const forecastMetrics = rawForecast && (rawForecast.requests > 0 || rawForecast.tokens > 0 || rawForecast.cost > 0)
      ? rawForecast
      : null;
    const hasWindowUsage = Boolean(
      usageEntry
      && usageEntry.definition.windowMode !== 'non_window'
      && (currentMetrics !== null || forecastMetrics !== null),
    );
    const isPriced = Boolean(
      (currentMetrics && (currentMetrics.pricedRequests > 0 || currentMetrics.estimatedCost > 0))
      || (forecastMetrics && forecastMetrics.cost > 0),
    );
    const actualLabel = currentMetrics
      ? formatInlineWindowUsage({
          cost: currentMetrics.estimatedCost,
          tokens: currentMetrics.totalTokens,
          requests: currentMetrics.totalRequests,
          priced: isPriced,
        })
      : null;
    const actualTooltip = currentMetrics
      ? t('ui.credQuota.usedInlineTip', {
          range: formatWindowTimeRange(currentMetrics.fromMs, currentMetrics.toMs, locale),
          requests: formatNumber(currentMetrics.totalRequests),
          tokens: formatCompactUsageCount(currentMetrics.totalTokens),
          cost: formatWindowUsd(currentMetrics.estimatedCost),
        })
      : undefined;
    const forecastLabel = forecastMetrics
      ? formatInlineWindowUsage({
          cost: forecastMetrics.cost,
          tokens: forecastMetrics.tokens,
          requests: forecastMetrics.requests,
          priced: isPriced,
        })
      : null;
    const forecastTooltip = forecastMetrics
      ? t('ui.credQuota.forecastInlineTip', {
          requests: formatNumber(forecastMetrics.requests),
          tokens: formatCompactUsageCount(forecastMetrics.tokens),
          cost: formatWindowUsd(forecastMetrics.cost),
        })
      : undefined;
    const combinedUsageTooltip = [
      actualTooltip,
      forecastLabel ? t('ui.credQuota.estCompact', { value: forecastLabel }) : undefined,
      forecastTooltip,
    ].filter(Boolean).join(' · ') || undefined;
    const isWideRow = row.kind === 'cloud-credits'
      || (percent === null && Boolean(row.detail))
      || Boolean(row.detail && row.detail.length > 24);
    const isRedundantRatio = Boolean(
      !row.preserveDetail
      && dense
      && percent !== null
      && row.detail
      && /^\d+(?:\.\d+)?\s*\/\s*\d+(?:\.\d+)?$/.test(row.detail.trim()),
    );

    return (
      <div
        className={`credential-quota-row ${tone}${isWideRow ? ' is-wide-row' : ''}${onInspectWindow ? ' is-inspectable' : ''}`}
        style={percent === null ? undefined : { '--quota-color': requestRateColor(percent / 100) } as CSSProperties}
        key={`${row.label}-${rowIndex}`}
        onClick={onInspectWindow ? (event) => {
          if ((event.target as HTMLElement).closest('button, summary, a')) return;
          onInspectWindow();
        } : undefined}
      >
        <div className="credential-quota-label">
          <span title={row.label}>{row.label}</span>
          <strong>
            {row.quotaAvailable
              ? t('quota.service.antigravity.available')
              : percent === null
                ? '—'
                : `${Math.round(percent)}%`}
          </strong>
        </div>
        <div
          className="credential-quota-track"
          role={percent === null ? undefined : 'progressbar'}
          aria-label={`${row.label} · ${t('authFiles.settings.quotaRemaining')}`}
          aria-valuemin={percent === null ? undefined : 0}
          aria-valuemax={percent === null ? undefined : 100}
          aria-valuenow={percent ?? undefined}
        >
          {percent === null ? <span className="sr-only">{t('authFiles.settings.quotaUnknown')}</span> : <i style={{ width: `${percent}%` }} />}
        </div>
        {hasWindowUsage || reset ? (
          <div className="credential-quota-window-footer">
            {hasWindowUsage ? (
              <div className="credential-quota-window-usage">
                {actualLabel ? (
                  <span className="quota-window-chip actual" title={combinedUsageTooltip}>
                    {t('ui.credQuota.usedCompact', { value: actualLabel })}
                  </span>
                ) : forecastLabel ? (
                  <span className="quota-window-chip forecast" title={forecastTooltip}>
                    {t('ui.credQuota.estCompact', { value: forecastLabel })}
                  </span>
                ) : null}
              </div>
            ) : null}
            {reset ? (
              <small className={dense ? 'credential-quota-reset-time' : undefined} title={dense ? reset : undefined}>
                {resetText}
              </small>
            ) : null}
          </div>
        ) : null}
        {row.detail ? (
          <small
            className={[
              dense ? 'credential-quota-row-detail' : '',
              isRedundantRatio ? 'is-redundant-ratio' : '',
            ].filter(Boolean).join(' ') || undefined}
            title={dense ? row.detail : undefined}
          >
            {row.detail}
          </small>
        ) : null}
      </div>
    );
  };

  const resetButtonNode = showReset ? (
    <button
      type="button"
      className="secondary-button tiny-button credential-quota-reset"
      onClick={onReset}
      disabled={disabled || !canResetQuota(file, quota)}
      title={t('quota.reset')}
    >
      {t(hasPendingClaudeReset(file) ? 'quota.claude.retry' : 'quota.reset')}
    </button>
  ) : null;
  const resetInFooter = compactLayout && quota.status === 'success';

  return (
    <section
      className={`credential-quota${compactLayout ? ' credential-quota-compact' : ''}${dense ? ' credential-quota-dense' : ''}`}
      aria-label={t('authFiles.quota.aria')}
      aria-busy={loading}
      title={denseMetadata || undefined}
    >
      {!compactLayout || (showReset && !resetInFooter) ? (
        <div className="credential-quota-heading">
          {!compactLayout ? <strong>{t('authFiles.settings.quotaRemaining')}</strong> : null}
          {!compactLayout && quota.plan ? <span className="credential-quota-plan">{quota.plan}</span> : null}
          {!resetInFooter ? resetButtonNode : null}
          {!compactLayout ? (
            <button
              type="button"
              className="link-button muted credential-quota-refresh"
              disabled={disabled || loading}
              onClick={onRefresh}
              title={disabled ? t('quota.fileDisabled') : t('authFiles.quota.refresh')}
            >
              {loading ? <LoaderCircle size={13} className="spin" /> : <RefreshCw size={13} />}
              {t(loading ? 'authFiles.quota.querying' : quota.status === 'idle' ? 'authFiles.quota.fetch' : 'common.refresh')}
            </button>
          ) : null}
        </div>
      ) : null}
      {loading ? (
        <div className="credential-quota-loading" role="status">
          <span>{t(quota.pendingAction === 'reset' ? 'quota.resetting' : 'authFiles.quota.loading')}</span>
          <div className="credential-quota-track indeterminate"><i /></div>
        </div>
      ) : null}
      {quota.status === 'idle' ? (
        <div className="credential-quota-idle-row">
          <p className="credential-quota-empty">
            {t(file.disabled === true ? 'authFiles.status.disabled' : dense ? 'quota.notFetched' : 'authFiles.settings.quotaIdle')}
          </p>
          {dense && file.disabled !== true ? (
            <button
              type="button"
              className="link-button credential-quota-fetch-inline"
              disabled={disabled}
              onClick={onRefresh}
            >
              <RefreshCw size={11} aria-hidden="true" />
              {t('ui.credQuota.fetchQuotaNow')}
            </button>
          ) : null}
        </div>
      ) : null}
      {quota.status === 'error' ? (
        <div className="credential-quota-error" role="status">
          {dense && error ? (
            <div className={`credential-quota-error-box${file.disabled !== true ? ' has-retry' : ''}`}>
              <details className="credential-quota-error-details">
                <summary title={error}>
                  <CircleAlert size={13} aria-hidden="true" />
                  <span>{t('authFiles.quota.failed')}</span>
                  <ChevronDown size={12} className="credential-quota-chevron" aria-hidden="true" />
                </summary>
                <small>{error}</small>
              </details>
              {file.disabled !== true ? (
                <button
                  type="button"
                  className="secondary-button tiny-button credential-quota-retry"
                  disabled={disabled}
                  onClick={onRefresh}
                >
                  <RefreshCw size={11} aria-hidden="true" />
                  <span>{t('common.retry')}</span>
                </button>
              ) : null}
            </div>
          ) : (
            <div className="credential-quota-error-simple">
              <div className="credential-quota-error-head">
                <span className="credential-quota-error-title">
                  <CircleAlert size={13} aria-hidden="true" />
                  <span>{t('authFiles.quota.failed')}</span>
                </span>
                {dense && file.disabled !== true ? (
                  <button
                    type="button"
                    className="secondary-button tiny-button credential-quota-retry"
                    disabled={disabled}
                    onClick={onRefresh}
                  >
                    <RefreshCw size={11} aria-hidden="true" />
                    <span>{t('common.retry')}</span>
                  </button>
                ) : null}
              </div>
              {error ? <small>{error}</small> : null}
            </div>
          )}
        </div>
      ) : null}
      {quota.status === 'success' ? (
        <>
          {quota.rows.length ? (
            <>
              <div className="credential-quota-rows">{visibleRows.map(renderRow)}</div>
              {hiddenRows.length > 0 ? (
                <details className="credential-quota-more">
                  <summary>{t('authFiles.health.details')} (+{hiddenRows.length})</summary>
                  <div className="credential-quota-rows">{hiddenRows.map(renderRow)}</div>
                </details>
              ) : null}
            </>
          ) : (
            <p className="credential-quota-empty">{t('authFiles.quota.empty')}</p>
          )}
          <CodexQuotaUpdatedAt file={file} quota={quota} />
          {!dense ? (
            <div className="credential-quota-footnotes">
              {quota.subscriptionActiveUntil ? (
                <small>{t('quota.subscriptionExpiry', { time: formatQuotaTimestamp(quota.subscriptionActiveUntil, locale) })}</small>
              ) : null}
              {accountCreditsLabel ? <small>{t('quota.creditBalance')}: {accountCreditsLabel}</small> : null}
            </div>
          ) : null}
          {dense ? (
            resetExpiries.length > 0 || (resetInFooter && resetButtonNode) ? (
              <div className={`credential-quota-reset-bar${resetExpiries.length > 0 && resetInFooter && resetButtonNode ? ' has-both' : ''}`}>
                {resetExpiries.length > 0 ? (
                  <details className="credential-quota-reset-disclosure">
                    <summary>
                      <CalendarClock size={12} aria-hidden="true" />
                      <span>{t('ui.credQuota.resetExpiriesCount', { count: resetExpiries.length })}</span>
                      <ChevronDown size={12} className="credential-quota-chevron" aria-hidden="true" />
                    </summary>
                    <ResetCreditExpiries quota={quota} />
                  </details>
                ) : null}
                {resetInFooter ? resetButtonNode : null}
              </div>
            ) : null
          ) : (
            <>
              <ResetCreditExpiries quota={quota} />
              {resetInFooter ? resetButtonNode : null}
            </>
          )}
          <MessageNotice message={quota.resetCreditsError ? name + ': ' + t('quota.resetCreditsWarning', { error: quota.resetCreditsError }) : null} />
        </>
      ) : null}
    </section>
  );
}
