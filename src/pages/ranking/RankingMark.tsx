import { useId } from 'react';
import { useI18n } from '../../i18n';
import { openExternalUrl } from '../../services/appSettings';

export const RANKING_PROJECT_URL = 'https://github.com/router-for-me/cpa-usage-ranking';
export const RANKING_PROJECT_NAME = 'CPA-Usage-Ranking';
export const RANKING_PROJECT_SLUG = 'router-for-me/cpa-usage-ranking';

export function GithubMark({ size = 16, className }: { size?: number; className?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" className={className}>
      <path d="M12 .5C5.65.5.5 5.65.5 12c0 5.08 3.29 9.39 7.86 10.91.58.11.79-.25.79-.56 0-.28-.01-1.02-.02-2-3.2.7-3.88-1.54-3.88-1.54-.52-1.33-1.28-1.69-1.28-1.69-1.05-.72.08-.71.08-.71 1.16.08 1.77 1.19 1.77 1.19 1.03 1.77 2.71 1.26 3.37.96.1-.75.4-1.26.73-1.55-2.55-.29-5.24-1.28-5.24-5.69 0-1.26.45-2.29 1.19-3.1-.12-.29-.52-1.47.11-3.06 0 0 .97-.31 3.18 1.18a11.06 11.06 0 0 1 5.79 0c2.21-1.49 3.18-1.18 3.18-1.18.63 1.59.23 2.77.11 3.06.74.81 1.19 1.84 1.19 3.1 0 4.42-2.69 5.39-5.26 5.68.41.36.78 1.06.78 2.14 0 1.55-.01 2.79-.01 3.17 0 .31.21.68.8.56A11.51 11.51 0 0 0 23.5 12C23.5 5.65 18.35.5 12 .5Z" />
    </svg>
  );
}

const RANKING_GRADIENTS = [
  { key: 'low', x1: 20, y1: 68, x2: 20, y2: 112, from: '#FBA992', to: '#F48768' },
  { key: 'mid', x1: 52, y1: 42, x2: 52, y2: 112, from: '#F78666', to: '#EC623D' },
  { key: 'high', x1: 84, y1: 14, x2: 84, y2: 112, from: '#F36D47', to: '#DC4720' },
  { key: 'dot', x1: 102, y1: 93, x2: 118, y2: 111, from: '#A67FF5', to: '#8250D5' },
] as const;

export function RankingMark({ size = 16, className }: { size?: number; className?: string }) {
  const id = useId().replace(/:/g, '');
  return (
    <svg width={size} height={size} viewBox="0 0 128 128" fill="none" aria-hidden="true" className={className}>
      <defs>
        {RANKING_GRADIENTS.map(g => (
          <linearGradient key={g.key} id={`${id}-${g.key}`} x1={g.x1} y1={g.y1} x2={g.x2} y2={g.y2} gradientUnits="userSpaceOnUse">
            <stop stopColor={g.from} /><stop offset="1" stopColor={g.to} />
          </linearGradient>
        ))}
      </defs>
      <rect x="9" y="68" width="22" height="44" rx="7" fill={`url(#${id}-low)`} />
      <rect x="41" y="42" width="22" height="70" rx="7" fill={`url(#${id}-mid)`} />
      <rect x="73" y="14" width="22" height="98" rx="7" fill={`url(#${id}-high)`} />
      <circle cx="110" cy="102" r="10" fill={`url(#${id}-dot)`} />
    </svg>
  );
}

const NAME_SLOT = '\u0000';

export function RankingAttribution() {
  const { t } = useI18n();
  const [before = '', after = ''] = t('ranking.attribution', { name: NAME_SLOT }).split(NAME_SLOT);
  return (
    <button type="button" className="ranking-attribution" onClick={() => void openExternalUrl({ url: RANKING_PROJECT_URL })} data-testid="ranking-attribution">
      <RankingMark size={13} className="ranking-attribution-mark" />
      <span>{before}<span className="ranking-attribution-name">{RANKING_PROJECT_NAME}</span>{after}</span>
    </button>
  );
}
