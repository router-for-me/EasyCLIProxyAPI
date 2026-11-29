import { Check, Coins, DollarSign, Percent, Send, X } from 'lucide-react';
import { useI18n } from '../i18n';
import { authFileRequestStats } from '../services/authFileRequests';
import {
  formatCompactUsageCount,
  formatWindowUsd,
  type CredentialHistoryUsageSummary,
} from '../services/credentialWindowUsage';
import { formatUsageNumber } from '../services/usageNumber';
import './AuthFileUsageSummary.css';

/** Credential counters show cumulative session counts, enriched with historical tokens and cost when available. */
export function AuthFileUsageSummary({
  file,
  history,
}: {
  file: Record<string, unknown>;
  history?: CredentialHistoryUsageSummary | null;
}) {
  const { t, locale, formatNumber } = useI18n();
  const { success, failure } = authFileRequestStats(file);
  const sum = success === null || failure === null ? null : success + failure;
  const total = sum !== null && Number.isSafeInteger(sum) ? sum : null;
  const rate = total !== null && total > 0 && success !== null ? success / total : null;
  const countText = (count: number | null) => count === null ? '—' : formatUsageNumber(count, locale);
  const exactCount = (count: number | null) => count === null ? '—' : formatNumber(count);
  const rateText = rate === null ? '—' : formatNumber(rate, { style: 'percent', maximumFractionDigits: 1 });

  const hasRichHistory = Boolean(
    history
    && (history.totalTokens > 0 || history.estimatedCost > 0 || history.totalRequests > 0),
  );

  const effectiveRequests = total !== null && total > 0
    ? total
    : history?.totalRequests ?? total;
  const effectiveRateText = rate !== null
    ? rateText
    : history?.successRate !== null && history?.successRate !== undefined
      ? formatNumber(history.successRate / 100, { style: 'percent', maximumFractionDigits: 1 })
      : rateText;

  const metrics = hasRichHistory && history
    ? [
        {
          key: 'total',
          Icon: Send,
          value: countText(effectiveRequests),
          caption: t('ui.credQuota.metricRequests'),
          label: `${t('usage.stat.requests')}: ${exactCount(effectiveRequests)}`,
        },
        {
          key: 'tokens',
          Icon: Coins,
          value: formatCompactUsageCount(history.totalTokens),
          caption: t('ui.credQuota.metricTokens'),
          label: `${t('ui.credQuota.metricTokens')}: ${formatNumber(history.totalTokens)}`,
        },
        {
          key: 'cost',
          Icon: DollarSign,
          value: formatWindowUsd(history.estimatedCost),
          caption: t('ui.credQuota.metricCost'),
          label: `${t('ui.credQuota.metricCost')}: ${formatWindowUsd(history.estimatedCost)}`,
        },
        {
          key: 'rate',
          Icon: Check,
          value: effectiveRateText,
          caption: t('ui.credQuota.metricSuccessRate'),
          label: t('authFiles.requests.rate', { rate: effectiveRateText }),
        },
      ]
    : [
        {
          key: 'total',
          Icon: Send,
          value: countText(total),
          caption: t('ui.credQuota.metricRequests'),
          label: `${t('usage.stat.requests')}: ${exactCount(total)}`,
        },
        {
          key: 'rate',
          Icon: Percent,
          value: rateText,
          caption: t('ui.credQuota.metricSuccessRate'),
          label: t('authFiles.requests.rate', { rate: rateText }),
        },
        {
          key: 'success',
          Icon: Check,
          value: countText(success),
          caption: t('ui.credQuota.metricSuccess'),
          label: t('authFiles.requests.success', { count: exactCount(success) }),
        },
        {
          key: 'failure',
          Icon: X,
          value: countText(failure),
          caption: t('ui.credQuota.metricFailure'),
          label: t('authFiles.requests.failure', { count: exactCount(failure) }),
        },
      ];

  return (
    <div className={`auth-file-usage${hasRichHistory ? ' is-rich' : ''}`} role="group" aria-label={t('authFiles.usage.title')}>
      <div className="auth-file-usage-scope">
        <span>{t('authFiles.usage.runtimeTotals')}</span>
        <small title={t('authFiles.requests.totalsHint')}>{t('authFiles.requests.totalsHint')}</small>
      </div>
      <div className="auth-file-usage-metrics">
        {metrics.map(({ key, Icon, value, caption, label }) => (
          <span key={key} className={`auth-file-usage-metric ${key}`} role="img" title={label} aria-label={label}>
            <Icon size={12} aria-hidden="true" />
            <strong aria-hidden="true">{value}</strong>
            {caption ? <small aria-hidden="true">{caption}</small> : null}
          </span>
        ))}
      </div>
    </div>
  );
}
