import { useI18n } from '../i18n';
import { usePrivacyMask } from '../privacy';
import type { OAuthAccountSummary } from '../services/authFiles';

export const OAUTH_ACCOUNT_PREVIEW_LIMIT = 2;

export function OAuthAccountPreview({
  accounts,
  providerName,
  onOpenAuthFiles,
}: {
  accounts: OAuthAccountSummary[];
  providerName: string;
  onOpenAuthFiles?: () => void;
}) {
  const { t } = useI18n();
  const privacy = usePrivacyMask();
  if (!accounts.length) return null;

  const visible = accounts.slice(0, OAUTH_ACCOUNT_PREVIEW_LIMIT);
  const hidden = accounts.slice(OAUTH_ACCOUNT_PREVIEW_LIMIT);
  const hiddenTitle = hidden
    .map((account) => privacy.text(account.label, account.identities))
    .join(', ');

  return (
    <ul className="oauth-account-list" aria-label={t('oauth.accounts.listLabel', { provider: providerName })}>
      {visible.map((account) => {
        const label = privacy.text(account.label, account.identities);
        const itemClass = [
          account.disabled ? 'disabled' : '',
          account.tone ? `tone-${account.tone}` : '',
        ].filter(Boolean).join(' ') || undefined;
        return (
          <li
            key={account.name}
            className={itemClass}
            title={account.disabled ? `${label} · ${t('oauth.accounts.disabled')}` : label}
          >
            <span className="oauth-account-label">{label}</span>
          </li>
        );
      })}
      {hidden.length > 0 ? (
        <li className="more" title={hiddenTitle || undefined}>
          {onOpenAuthFiles ? (
            <button
              type="button"
              className="oauth-account-more-button"
              onClick={onOpenAuthFiles}
              title={hiddenTitle || t('oauth.accounts.view', { provider: providerName })}
            >
              {t('oauth.accounts.more', { count: hidden.length })}
            </button>
          ) : (
            t('oauth.accounts.more', { count: hidden.length })
          )}
        </li>
      ) : null}
    </ul>
  );
}
