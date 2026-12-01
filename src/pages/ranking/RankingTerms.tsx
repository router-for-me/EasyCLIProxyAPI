import { Check, Clock, X } from 'lucide-react';
import { Checkbox } from '../../components/Checkbox';
import { EmptyState } from '../../components/EmptyState';
import { useI18n } from '../../i18n';
import type { MessageKey } from '../../i18n/resources';
import { openExternalUrl } from '../../services/appSettings';
import type { PreviewModelShare } from '../../types/ranking';
import { RANKING_PROJECT_SLUG, RANKING_PROJECT_URL, RankingMark } from './RankingMark';
import { RankingPreviewRows } from './RankingPreviewModal';

const SENT: readonly MessageKey[] = [
  'ranking.terms.sent_usage',
  'ranking.terms.sent_requests',
  'ranking.terms.sent_profile',
  'ranking.terms.sent_client',
  'ranking.terms.sent_identity',
];

const WITHHELD: readonly MessageKey[] = [
  'ranking.terms.withheld_content',
  'ranking.terms.withheld_secrets',
  'ranking.terms.withheld_records',
  'ranking.terms.withheld_account',
];

const RULES: readonly { title: MessageKey; body: MessageKey }[] = [
  { title: 'ranking.terms.rule_genuine_title', body: 'ranking.terms.rule_genuine_body' },
  { title: 'ranking.terms.rule_inflate_title', body: 'ranking.terms.rule_inflate_body' },
  { title: 'ranking.terms.rule_identity_title', body: 'ranking.terms.rule_identity_body' },
];

function hostOf(serviceURL: string): string {
  try {
    return new URL(serviceURL).host;
  } catch {
    return serviceURL;
  }
}

export interface RankingTermsProps {
  serviceURL: string;
  isDefaultService: boolean;
  syncIntervalMinutes: number;
  isAgreed: boolean;
  onAgreedChange: (isAgreed: boolean) => void;
  isPreviewExpanded: boolean;
  previewShares: readonly PreviewModelShare[];
  isPreviewLoaded: boolean;
}

export function RankingTerms({
  serviceURL,
  isDefaultService,
  syncIntervalMinutes,
  isAgreed,
  onAgreedChange,
  isPreviewExpanded,
  previewShares,
  isPreviewLoaded,
}: RankingTermsProps) {
  const { t } = useI18n();
  return (
    <div className="ranking-terms" data-testid="ranking-terms">
      <section className="ranking-terms-section">
        <h4 className="ranking-terms-heading">{t('ranking.terms.destination_heading')}</h4>
        <div className="ranking-terms-destination">
          <RankingMark size={32} />
          <div className="ranking-terms-destination-text">
            {isDefaultService ? (
              <button
                type="button"
                className="link-button ranking-terms-destination-name"
                onClick={() => void openExternalUrl({ url: RANKING_PROJECT_URL })}
              >
                {RANKING_PROJECT_SLUG}
              </button>
            ) : (
              <span className="ranking-terms-destination-name">{hostOf(serviceURL)}</span>
            )}
            <span className="ranking-terms-destination-host">
              {t(isDefaultService ? 'ranking.terms.official' : 'ranking.terms.custom')}
            </span>
          </div>
        </div>
      </section>

      <section className="ranking-terms-section">
        <h4 className="ranking-terms-heading">{t('ranking.terms.scope_heading')}</h4>
        <div className="ranking-terms-scope">
          <div>
            <h5 className="ranking-terms-scope-title">{t('ranking.terms.sent_heading')}</h5>
            <ul className="ranking-terms-list" data-kind="sent">
              {SENT.map((key) => (
                <li key={key}>
                  <Check size={14} aria-hidden="true" />
                  <span>{t(key)}</span>
                </li>
              ))}
            </ul>
          </div>
          <div>
            <h5 className="ranking-terms-scope-title">{t('ranking.terms.withheld_heading')}</h5>
            <ul className="ranking-terms-list" data-kind="withheld">
              {WITHHELD.map((key) => (
                <li key={key}>
                  <X size={14} aria-hidden="true" />
                  <span>{t(key)}</span>
                </li>
              ))}
            </ul>
          </div>
        </div>
        {isPreviewExpanded ? (
          <div className="ranking-terms-preview">
            {previewShares.length > 0 ? (
              <RankingPreviewRows shares={previewShares} />
            ) : isPreviewLoaded ? (
              <EmptyState variant="compact" title={t('ranking.drawer.preview_empty')} />
            ) : (
              <div className="ranking-loading-placeholder is-compact" />
            )}
          </div>
        ) : null}
      </section>

      <section className="ranking-terms-section">
        <h4 className="ranking-terms-heading">{t('ranking.terms.rules_heading')}</h4>
        <ul className="ranking-terms-rules">
          {RULES.map((rule) => (
            <li key={rule.title}>
              <strong>{t(rule.title)}</strong>
              <span>{t(rule.body)}</span>
            </li>
          ))}
        </ul>
        <p className="ranking-terms-penalty">{t('ranking.terms.penalty')}</p>
      </section>

      <div className="ranking-terms-sync-note" data-testid="ranking-terms-default-off-note">
        <Clock size={15} aria-hidden="true" />
        <span>{t('ranking.terms.default_off_note', { minutes: String(syncIntervalMinutes) })}</span>
      </div>

      <Checkbox
        checked={isAgreed}
        onChange={(event) => onAgreedChange(event.currentTarget.checked)}
        label={t('ranking.terms.agree')}
        className="ranking-terms-agree"
        data-testid="ranking-terms-agree"
      />
    </div>
  );
}
