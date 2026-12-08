import { useId, useState } from 'react';
import { ExternalLink, Eye, EyeOff } from 'lucide-react';
import { openExternalUrl } from '../../../../services/appSettings';
import { useTranslation } from '../../translation';
import { Button } from '../../primitives';
import styles from './Blocks.module.scss';

export const GITHUB_TOKEN_CREATE_URL = 'https://github.com/settings/tokens/new?description=EasyCLIProxyAPI';

export function GitHubTokenField({
  value,
  disabled,
  describedBy,
  onChange,
}: {
  value: string;
  disabled?: boolean;
  describedBy?: string;
  onChange: (value: string) => void;
}) {
  const { t } = useTranslation();
  const [revealed, setRevealed] = useState(false);
  const [openError, setOpenError] = useState<string | null>(null);
  const hintId = useId();
  const errorId = useId();

  const toggleLabel = t(
    revealed
      ? 'config_management.visual.sections.server.github_token_hide'
      : 'config_management.visual.sections.server.github_token_show',
  );
  const ariaDescribedBy = [describedBy, hintId, openError ? errorId : ''].filter(Boolean).join(' ') || undefined;

  const handleCreateToken = () => {
    setOpenError(null);
    void openExternalUrl({ url: GITHUB_TOKEN_CREATE_URL }).catch((cause) => {
      setOpenError(cause instanceof Error ? cause.message : String(cause));
    });
  };

  return (
    <div className={styles.githubTokenField}>
      <div className={styles.githubTokenRow}>
        <div className={styles.secretInputWrap}>
          <input
            className={`input ${styles.secretInput}`}
            type={revealed ? 'text' : 'password'}
            value={value}
            placeholder="ghp_…"
            autoComplete="new-password"
            spellCheck={false}
            disabled={disabled}
            aria-label={t('config_management.visual.sections.server.github_token')}
            aria-describedby={ariaDescribedBy}
            onChange={(event) => onChange(event.target.value)}
          />
          <button
            type="button"
            className={`${styles.secretToggle}${revealed ? ` ${styles.secretToggleRevealed}` : ''}`}
            disabled={disabled}
            aria-pressed={revealed}
            aria-label={toggleLabel}
            title={toggleLabel}
            onClick={() => setRevealed((current) => !current)}
          >
            {revealed ? <Eye size={15} strokeWidth={1.75} aria-hidden="true" /> : <EyeOff size={15} strokeWidth={1.75} aria-hidden="true" />}
          </button>
        </div>
        <Button
          variant="secondary"
          className={styles.githubTokenCreateButton}
          onClick={handleCreateToken}
        >
          <ExternalLink size={15} aria-hidden="true" />
          {t('config_management.visual.sections.server.github_token_create')}
        </Button>
      </div>
      <p id={hintId} className={styles.githubTokenHint}>
        {t('config_management.visual.sections.server.github_token_create_hint')}
      </p>
      {openError ? (
        <div id={errorId} className="error-box" role="alert">
          {openError}
        </div>
      ) : null}
    </div>
  );
}
