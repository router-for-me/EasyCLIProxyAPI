import type { FC } from 'react';
import appLogo from '../../assets/logo.jpg';
import { Tooltip } from '../../components/Tooltip';
import { useI18n } from '../../i18n';

interface ClientMarkProps {
  size: number;
}

export interface RankingClientIdentity {
  name: string;
  Mark: FC<ClientMarkProps>;
}

const EcpaMark: FC<ClientMarkProps> = ({ size }) => (
  <img
    src={appLogo}
    alt=""
    width={size}
    height={size}
    className="ranking-client-logo-img"
    aria-hidden="true"
  />
);

const OmcMark: FC<ClientMarkProps> = ({ size }) => (
  <svg viewBox="2 2 60 60" width={size} height={size} aria-hidden="true" focusable="false">
    <path
      className="ranking-client-omc-ink"
      fill="#1e1e20"
      d="M 13 2 H 51 A 11 11 0 0 1 62 13 V 30 H 47 V 19 A 2 2 0 0 0 45 17 H 19 A 2 2 0 0 0 17 19 V 45 A 2 2 0 0 0 19 47 H 26 V 62 H 13 A 11 11 0 0 1 2 51 V 13 A 11 11 0 0 1 13 2 Z"
    />
    <path
      className="ranking-client-omc-accent"
      fill="#1c6ba3"
      d="M 47 36 H 62 V 51 A 11 11 0 0 1 51 62 H 32 V 47 H 45 A 2 2 0 0 0 47 45 Z"
    />
  </svg>
);

const KeeperMark: FC<ClientMarkProps> = ({ size }) => (
  <svg viewBox="13.5 -3.2 168 168" width={size} height={size} aria-hidden="true" focusable="false">
    <g transform="translate(12 20)">
      <rect x="12" y="52" width="52" height="60" rx="10" fill="#2563eb" fillOpacity=".9" transform="rotate(-38 38 82)" />
      <rect x="29" y="27" width="48" height="64" rx="10" fill="#06b6d4" fillOpacity=".82" transform="rotate(-13 53 59)" />
      <rect x="61" y="8" width="50" height="68" rx="10" fill="#10b981" fillOpacity=".78" transform="rotate(24 86 42)" />
      <rect x="96" y="26" width="48" height="64" rx="10" fill="#fbbf24" fillOpacity=".82" transform="rotate(41 120 58)" />
      <rect x="116" y="51" width="47" height="61" rx="10" fill="#fb5a5a" fillOpacity=".82" transform="rotate(15 139.5 81.5)" />
      <rect x="94" y="70" width="58" height="40" rx="10" fill="#db2777" fillOpacity=".82" transform="rotate(2 123 90)" />
    </g>
  </svg>
);

const RANKING_CLIENTS: Readonly<Record<string, RankingClientIdentity>> = {
  'easy-cliproxyapi': { name: 'EasyCLIProxyAPI', Mark: EcpaMark },
  ecpa: { name: 'EasyCLIProxyAPI', Mark: EcpaMark },
  'oh-my-cpa': { name: 'Oh-My-CPA', Mark: OmcMark },
  keeper: { name: 'Keeper', Mark: KeeperMark },
};

export function resolveRankingClient(slug: string): RankingClientIdentity | undefined {
  return Object.prototype.hasOwnProperty.call(RANKING_CLIENTS, slug) ? RANKING_CLIENTS[slug] : undefined;
}

const MARK_SIZE = 14;

export function RankingClientList({ slugs, className }: { slugs?: readonly string[]; className?: string }) {
  const { t } = useI18n();
  const clients = (slugs ?? []).flatMap((slug) => {
    const client = resolveRankingClient(slug);
    return client ? [{ slug, ...client }] : [];
  });
  if (clients.length === 0) return null;

  return (
    <span
      role="list"
      aria-label={t('ranking.table.clients_label')}
      className={['ranking-clients', className].filter(Boolean).join(' ')}
      data-testid="ranking-row-clients"
    >
      {clients.map(({ slug, name, Mark }) => {
        const tip = t('ranking.table.client_reported', { client: name });
        return (
          <span key={slug} role="listitem" className="ranking-client-tile">
            <Tooltip content={tip}>
              <span
                role="img"
                aria-label={tip}
                tabIndex={0}
                className="ranking-client-mark"
              >
                <Mark size={MARK_SIZE} />
              </span>
            </Tooltip>
          </span>
        );
      })}
    </span>
  );
}
