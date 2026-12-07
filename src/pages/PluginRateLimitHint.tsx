import { KeyRound } from 'lucide-react';
import { useI18n } from '../i18n';
import { pluginText } from '../i18n/plugins';
import { openConfigManagementField } from '../services/configManagementNavigation';

export const isGitHubRateLimit = (msg: string) => /plugin_store_rate_limited|GitHub API rate limited/i.test(msg);

export function GitHubTokenHint() {
  const { locale } = useI18n();
  return (
    <span className="plugin-rate-limit-hint">{pluginText('rateLimitHint', locale)}
      <button type="button" className="secondary-button compact-button" onClick={() => openConfigManagementField('githubToken')}>
        <KeyRound size={14} aria-hidden="true" />{pluginText('configureToken', locale)}
      </button>
    </span>
  );
}
