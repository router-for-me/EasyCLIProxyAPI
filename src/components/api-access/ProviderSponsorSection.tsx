import { useEffect, useState } from 'react';
import { ChevronDown, ChevronUp, ExternalLink } from 'lucide-react';
import { useI18n } from '../../i18n';
import { Button } from '../Button';
import { openExternalUrl } from '../../services/appSettings';
import {
  fetchCloudSponsors,
  readCachedSponsors,
  resolveSponsorApiEndpoint,
  type CloudSponsorItem,
} from '../../services/sponsors';
import './ProviderSponsorSection.css';

const COLLAPSED_KEY = 'ecpa.sponsors.collapsed.v1';

const readCollapsed = (): boolean => {
  if (typeof window === 'undefined') return false;
  try {
    return window.localStorage.getItem(COLLAPSED_KEY) === '1';
  } catch {
    return false;
  }
};

export function ProviderSponsorSection() {
  const { locale, t } = useI18n();
  const isZh = locale.toLowerCase().startsWith('zh');
  const [items, setItems] = useState<CloudSponsorItem[]>(() => {
    const endpoint = resolveSponsorApiEndpoint();
    if (!endpoint) return [];
    const cached = readCachedSponsors(endpoint);
    return cached?.enabled ? cached.items : [];
  });
  const [brokenLogos, setBrokenLogos] = useState<Record<string, boolean>>({});
  const [collapsed, setCollapsed] = useState<boolean>(readCollapsed);

  useEffect(() => {
    const endpoint = resolveSponsorApiEndpoint();
    if (!endpoint) {
      setItems([]);
      return;
    }
    const controller = new AbortController();
    void fetchCloudSponsors(endpoint, controller.signal).then((payload) => {
      if (controller.signal.aborted || !payload) return;
      setItems(payload.enabled ? payload.items : []);
    });
    return () => controller.abort();
  }, []);

  if (items.length === 0) return null;

  const toggleCollapsed = () => {
    setCollapsed((cur) => {
      const next = !cur;
      try { window.localStorage.setItem(COLLAPSED_KEY, next ? '1' : '0'); } catch {}
      return next;
    });
  };

  return (
    <section className={`panel api-sponsor-panel${collapsed ? ' is-collapsed' : ''}`} aria-label={t('apiAccess.sponsors.title')}>
      <div className="api-sponsor-header">
        <div className="api-sponsor-heading">
          <strong>{t('apiAccess.sponsors.title')}</strong>
        </div>
        <Button
          variant="ghost"
          size="xs"
          icon={collapsed ? <ChevronDown size={12} aria-hidden="true" /> : <ChevronUp size={12} aria-hidden="true" />}
          onClick={toggleCollapsed}
        >
          {collapsed ? t('apiAccess.sponsors.expand') : t('apiAccess.sponsors.collapse')}
        </Button>
      </div>

      {!collapsed ? (
        <div className="api-sponsor-grid">
          {items.map((item) => {
            const sub = isZh ? (item.subtitle.zh || item.subtitle.en) : (item.subtitle.en || item.subtitle.zh);
            const showLogo = Boolean(item.logoUrl) && !brokenLogos[item.logoUrl];
            return (
              <a
                className="api-sponsor-card"
                key={item.id}
                href={item.url}
                target="_blank"
                rel="noopener noreferrer"
                title={sub ? `${item.name} · ${sub}` : item.name}
                onClick={(event) => {
                  event.preventDefault();
                  void openExternalUrl({ url: item.url }).catch(() => undefined);
                }}
              >
                {showLogo ? (
                  <img
                    className="api-sponsor-logo-img"
                    src={item.logoUrl}
                    alt=""
                    aria-hidden="true"
                    onError={() => setBrokenLogos((cur) => ({ ...cur, [item.logoUrl]: true }))}
                  />
                ) : (
                  <span className="api-sponsor-logo-fallback" aria-hidden="true">
                    {item.name.slice(0, 2).toUpperCase()}
                  </span>
                )}
                <span className="api-sponsor-card-name">{item.name}</span>
                <ExternalLink size={12} className="api-sponsor-card-arrow" aria-hidden="true" />
              </a>
            );
          })}
        </div>
      ) : null}
    </section>
  );
}
