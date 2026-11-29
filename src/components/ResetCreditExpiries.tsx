import { useI18n } from '../i18n';
import { formatQuotaTimestamp, quotaResetExpiries, type QuotaState } from '../services/quotaService';
import './ResetCreditExpiries.css';

export function ResetCreditExpiries({ quota }: { quota: QuotaState }) {
  const { locale, t } = useI18n();
  const expiries = quotaResetExpiries(quota);
  if (!expiries.length) return null;
  return <div className="reset-credit-expiries">
    <ol>{expiries.map((expiry, index) => <li key={`${expiry}-${index}`}>
      <span className="reset-credit-expiry-label">
        <em className="reset-credit-expiry-index" aria-hidden="true">{index + 1}</em>
        <span>{t('quota.resetCreditExpiry', { index: index + 1 })}</span>
      </span>
      <span className="reset-credit-expiry-time">{formatQuotaTimestamp(expiry, locale)}</span>
    </li>)}</ol>
  </div>;
}
