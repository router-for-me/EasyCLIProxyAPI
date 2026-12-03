import { useId, type FC } from 'react';
import { Tooltip } from '../../components/Tooltip';
import { useI18n } from '../../i18n';

interface ClientMarkProps {
  size: number;
}

export interface RankingClientIdentity {
  name: string;
  Mark: FC<ClientMarkProps>;
}

const SQUARE_KEYLINE_INSET = 1;

const EcpaMark: FC<ClientMarkProps> = ({ size }) => {
  const gradientId = `${useId().replace(/:/g, '')}-bg`;
  return (
    <svg viewBox="0 0 64 64" width={size} height={size} fill="none" aria-hidden="true" focusable="false">
      <defs>
        <linearGradient id={gradientId} x1="0" y1="64" x2="64" y2="0" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#1fb0d0" />
          <stop offset="50%" stopColor="#9ed397" />
          <stop offset="100%" stopColor="#f9dc2e" />
        </linearGradient>
      </defs>
      <rect width="64" height="64" rx="9.5" fill={`url(#${gradientId})`} />
      <path
        d="M32 5.5 Q40.8 23.2 58.5 32 Q40.8 40.8 32 58.5 Q23.2 40.8 5.5 32 Q23.2 23.2 32 5.5 Z"
        stroke="#3c2213"
        strokeWidth="3.4"
        strokeLinejoin="round"
      />
      <g transform="translate(32 32) scale(1.18) translate(-12 -12)">
        <path
          fill="#3c2213"
          fillRule="evenodd"
          d="M21.55 10.004a5.416 5.416 0 00-.478-4.501c-1.217-2.09-3.662-3.166-6.05-2.66A5.59 5.59 0 0010.831 1C8.39.995 6.224 2.546 5.473 4.838A5.553 5.553 0 001.76 7.496a5.487 5.487 0 00.691 6.5 5.416 5.416 0 00.477 4.502c1.217 2.09 3.662 3.165 6.05 2.66A5.586 5.586 0 0013.168 23c2.443.006 4.61-1.546 5.361-3.84a5.553 5.553 0 003.715-2.66 5.488 5.488 0 00-.693-6.497v.001zm-8.381 11.558a4.199 4.199 0 01-2.675-.954c.034-.018.093-.05.132-.074l4.44-2.53a.71.71 0 00.364-.623v-6.176l1.877 1.069c.02.01.033.029.036.05v5.115c-.003 2.274-1.87 4.118-4.174 4.123zM4.192 17.78a4.059 4.059 0 01-.498-2.763c.032.02.09.055.131.078l4.44 2.53c.225.13.504.13.73 0l5.42-3.088v2.138a.068.068 0 01-.027.057L9.9 19.288c-1.999 1.136-4.552.46-5.707-1.51h-.001zM3.023 8.216A4.15 4.15 0 015.198 6.41l-.002.151v5.06a.711.711 0 00.364.624l5.42 3.087-1.876 1.07a.067.067 0 01-.063.005l-4.489-2.559c-1.995-1.14-2.679-3.658-1.53-5.63h.001zm15.417 3.54l-5.42-3.088L14.896 7.6a.067.067 0 01.063-.006l4.489 2.557c1.998 1.14 2.683 3.662 1.529 5.633a4.163 4.163 0 01-2.174 1.807V12.38a.71.71 0 00-.363-.623zm1.867-2.773a6.04 6.04 0 00-.132-.078l-4.44-2.53a.731.731 0 00-.729 0l-5.42 3.088V7.325a.068.068 0 01.027-.057L14.1 4.713c2-1.137 4.555-.46 5.707 1.513.487.833.664 1.809.499 2.757h.001zm-11.741 3.81l-1.877-1.068a.065.065 0 01-.036-.051V6.559c.001-2.277 1.873-4.122 4.181-4.12.976 0 1.92.338 2.671.954-.034.018-.092.05-.131.073l-4.44 2.53a.71.71 0 00-.365.623l-.003 6.173v.002zm1.02-2.168L12 9.25l2.414 1.375v2.75L12 14.75l-2.415-1.375v-2.75z"
        />
      </g>
    </svg>
  );
};

const OmcMark: FC<ClientMarkProps> = ({ size }) => {
  const inset = size - 2 * SQUARE_KEYLINE_INSET;
  return (
    <svg viewBox="2 2 60 60" width={inset} height={inset} aria-hidden="true" focusable="false">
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
};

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

const ECPA_CLIENT: RankingClientIdentity = { name: 'EasyCLIProxyAPI', Mark: EcpaMark };

const RANKING_CLIENTS: Readonly<Record<string, RankingClientIdentity>> = {
  'easy-cliproxyapi': ECPA_CLIENT,
  ecpa: ECPA_CLIENT,
  'oh-my-cpa': { name: 'Oh-My-CPA', Mark: OmcMark },
  keeper: { name: 'Keeper', Mark: KeeperMark },
};

export function resolveRankingClient(slug: string): RankingClientIdentity | undefined {
  return Object.prototype.hasOwnProperty.call(RANKING_CLIENTS, slug) ? RANKING_CLIENTS[slug] : undefined;
}

export function resolveRankingClients(slugs?: readonly string[]): Array<RankingClientIdentity & { slug: string }> {
  const seen = new Set<RankingClientIdentity>();
  return (slugs ?? []).flatMap((slug) => {
    const client = resolveRankingClient(slug);
    if (!client || seen.has(client)) return [];
    seen.add(client);
    return [{ slug, ...client }];
  });
}

const MARK_SIZE = 14;

export function RankingClientList({ slugs, className }: { slugs?: readonly string[]; className?: string }) {
  const { t } = useI18n();
  const clients = resolveRankingClients(slugs);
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
