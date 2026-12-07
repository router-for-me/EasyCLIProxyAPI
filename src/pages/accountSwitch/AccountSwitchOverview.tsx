import { useMemo, useState } from 'react';
import { ArrowUpRight, Download, Plus, RotateCw, Search, Unplug } from 'lucide-react';
import { useI18n } from '../../i18n';
import { usePrivacyMask } from '../../privacy';
import type { AccountSwitchCategoryFilter } from '../../navigation';
import { Tabs, type TabItem } from '../../components/Tabs';
import {
  PLATFORM_VISUAL_META, platformsInCategory,
  type AccountSummary, type PlatformRuntimeStatus, type SwitchPlatformId,
} from '../../services/accountSwitch';
import { averageRemainingQuota, cx, isProxyMode, quotaTone } from './AccountSwitchHelpers';
import {
  AccountExpiryStack, BusyButton, CompactQuotaPills, CopyMiniButton,
  PlatformBrandSlot, QuotaMeterGrid, SwitchCtaButton, TierPill,
} from './AccountSwitchParts';

type OverviewTab = AccountSwitchCategoryFilter | 'all-accounts';
type AddAccountTab = 'local' | 'oauth' | 'cpa' | 'json';

interface AccountSwitchOverviewProps {
  platforms: PlatformRuntimeStatus[];
  accountsByPlatform: Partial<Record<SwitchPlatformId, AccountSummary[]>>;
  categoryFilter: AccountSwitchCategoryFilter;
  onCategoryChange: (next: AccountSwitchCategoryFilter) => void;
  onSelectPlatform: (platform: SwitchPlatformId) => void;
  onQuickSwitch: (platform: SwitchPlatformId, account: AccountSummary, forceDialog?: boolean) => void;
  onQuickAdd: (platform: SwitchPlatformId, tab?: AddAccountTab) => void;
  onQuickCaptureLocal: (platform: SwitchPlatformId) => void;
  onDecoupleProxy: (platform: SwitchPlatformId) => void;
  onRefreshPlatformQuota: (platform: SwitchPlatformId, accountIds?: string[]) => void;
  onCopyAccount: (account: AccountSummary) => void;
  copiedAccountId: string | null;
  switchingAccountId: string | null;
  capturingPlatformId: SwitchPlatformId | null;
  decouplingPlatform: SwitchPlatformId | null;
  refreshingPlatformId: SwitchPlatformId | null;
}

const preferredAddTab = (item: PlatformRuntimeStatus): AddAccountTab =>
  item.localCredential.detected || item.installed ? 'local' : item.supportsOauth ? 'oauth' : item.supportsCpaImport ? 'cpa' : 'json';

const availableRank = (item: PlatformRuntimeStatus) =>
  item.localCredential.detected ? 0 : item.running ? 1 : item.installed ? 2 : 3;

export function AccountSwitchOverview(props: AccountSwitchOverviewProps) {
  const {
    platforms, accountsByPlatform, categoryFilter, onCategoryChange, onSelectPlatform,
    onQuickSwitch, onQuickAdd, onQuickCaptureLocal, onDecoupleProxy, onRefreshPlatformQuota,
    onCopyAccount, copiedAccountId, switchingAccountId, capturingPlatformId, decouplingPlatform, refreshingPlatformId,
  } = props;
  const { locale, t } = useI18n();
  const mask = usePrivacyMask();
  const [showAllAccounts, setShowAllAccounts] = useState(false);
  const [globalSearch, setGlobalSearch] = useState('');

  const stats = useMemo(() => {
    let totalAccounts = 0;
    let directCount = 0;
    let cli = 0;
    let ide = 0;
    const configured: PlatformRuntimeStatus[] = [];
    const proxyPlatforms: PlatformRuntimeStatus[] = [];
    for (const item of platforms) {
      totalAccounts += item.accountCount;
      if (item.category === 'official-cli') cli += 1;
      else ide += 1;
      if (item.accountCount > 0) {
        configured.push(item);
        if (item.proxy.mode === 'direct') directCount += 1;
        else if (isProxyMode(item.proxy.mode)) proxyPlatforms.push(item);
      }
    }
    return { totalAccounts, directCount, configured, proxyPlatforms, cli, ide };
  }, [platforms]);

  const filteredConfigured = useMemo(() => platformsInCategory(stats.configured, categoryFilter), [stats.configured, categoryFilter]);
  const unconfiguredPlatforms = useMemo(
    () => platformsInCategory(platforms.filter((p) => p.accountCount === 0), categoryFilter).sort((a, b) => availableRank(a) - availableRank(b)),
    [platforms, categoryFilter],
  );

  const allPlatformRows = useMemo(() => {
    const q = globalSearch.trim().toLowerCase();
    const rows: Array<{ status: PlatformRuntimeStatus; account: AccountSummary }> = [];
    for (const status of platforms) {
      for (const account of accountsByPlatform[status.platform] ?? []) {
        if (q) {
          const hay = `${status.displayName} ${account.label} ${account.email ?? ''} ${account.planType ?? ''} ${account.notes ?? ''} ${account.tags.join(' ')}`.toLowerCase();
          if (!hay.includes(q)) continue;
        }
        rows.push({ status, account });
      }
    }
    return rows;
  }, [platforms, accountsByPlatform, globalSearch]);

  const handleSelectTab = (tab: OverviewTab) => {
    if (tab === 'all-accounts') setShowAllAccounts(true);
    else {
      setShowAllAccounts(false);
      onCategoryChange(tab);
    }
  };

  const tabItems: TabItem<OverviewTab>[] = (
    [
      ['all', 'accountSwitch.category.all', platforms.length],
      ['official-cli', 'accountSwitch.category.officialCli', stats.cli],
      ['ai-ide', 'accountSwitch.category.aiIde', stats.ide],
      ['all-accounts', 'accountSwitch.overview.allAccountsTab', stats.totalAccounts],
    ] as const
  ).map(([value, labelKey, count]) => ({
    value, id: `as-overview-tab-${value}`, label: (<><span>{t(labelKey)}</span><em>{count}</em></>),
  }));

  return (
    <div className="fd-overview">
      <div className="fd-ribbon">
        <div className="fd-kpis">
          <button type="button" className="fd-kpi fd-kpi-clickable" onClick={() => handleSelectTab('all-accounts')}>
            <strong>{stats.totalAccounts}</strong><span>{t('accountSwitch.overview.kpiAccounts')}</span>
          </button>
          <i className="fd-kpi-sep" aria-hidden="true" />
          <div className="fd-kpi">
            <strong>{stats.configured.length}<em>/{platforms.length}</em></strong><span>{t('accountSwitch.overview.kpiPlatforms')}</span>
          </div>
          <i className="fd-kpi-sep" aria-hidden="true" />
          <div className="fd-kpi">
            <strong className="is-emerald">{stats.directCount}</strong><span>{t('accountSwitch.overview.kpiDirect')}</span>
          </div>
          {stats.proxyPlatforms.length > 0 ? (
            <>
              <i className="fd-kpi-sep" aria-hidden="true" />
              <button type="button" className="fd-kpi fd-kpi-clickable" onClick={() => onSelectPlatform(stats.proxyPlatforms[0].platform)}>
                <strong className="is-amber">{stats.proxyPlatforms.length}</strong><span>{t('accountSwitch.overview.kpiProxy')}</span>
              </button>
            </>
          ) : null}
        </div>
        <Tabs className="fd-underline-tabs" buttonClassName="fd-utab" aria-label={t('app.nav.accountSwitching.subpages')} value={showAllAccounts ? 'all-accounts' : categoryFilter} onChange={handleSelectTab} items={tabItems} />
      </div>

      {showAllAccounts ? (
        <div className="fd-all-accounts">
          <div className="fd-all-accounts-bar">
            <div className="fd-search fd-search-wide">
              <Search size={13} aria-hidden="true" />
              <input type="search" value={globalSearch} onChange={(e) => setGlobalSearch(e.target.value)} placeholder={t('accountSwitch.overview.allAccountsSearch')} aria-label={t('accountSwitch.overview.allAccountsSearch')} />
            </div>
          </div>
          {allPlatformRows.length === 0 ? (
            <div className="fd-all-empty">{t('accountSwitch.overview.allAccountsEmpty')}</div>
          ) : (
            <div className="fd-compact-list">
              {allPlatformRows.map(({ status, account }) => {
                const displayLabel = mask.text(account.label);
                return (
                  <div key={`${status.platform}:${account.id}`} data-all-account-id={account.id} className={cx('fd-compact-row', account.isActive && 'is-active')}>
                    <button type="button" className="fd-platform-tag-btn" onClick={() => onSelectPlatform(status.platform)} title={status.displayName}>
                      <PlatformBrandSlot platform={status.platform} size={14} /><span>{status.displayName}</span>
                    </button>
                    {account.isActive ? <span className="fd-active-dot" aria-hidden="true" /> : null}
                    <span className="fd-card-email" title={displayLabel}>{displayLabel}</span>
                    <CopyMiniButton copied={copiedAccountId === account.id} onClick={() => onCopyAccount(account)} t={t} />
                    <TierPill planType={account.planType} xs />
                    <CompactQuotaPills account={account} locale={locale} t={t} refreshing={refreshingPlatformId === status.platform} onRefresh={() => onRefreshPlatformQuota(status.platform, [account.id])} />
                    <div className="fd-card-actions is-right">
                      <SwitchCtaButton isActive={account.isActive} isSwitching={switchingAccountId === account.id} disabled={switchingAccountId !== null} activeIcon="check" onSwitch={(shift) => onQuickSwitch(status.platform, account, shift)} t={t} />
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      ) : (
        <>
          {filteredConfigured.length > 0 ? (
            <div className="fd-deck-grid">
              {filteredConfigured.map((platform) => {
                const list = accountsByPlatform[platform.platform] ?? [];
                const activeAccount = list.find((item) => item.isActive || item.id === platform.activeAccountId) ?? list[0] ?? null;
                const standbyAccounts = list.filter((item) => item.id !== activeAccount?.id).sort((a, b) => averageRemainingQuota(b) - averageRemainingQuota(a));
                const isProxy = isProxyMode(platform.proxy.mode);
                const isRefreshing = refreshingPlatformId === platform.platform;
                return (
                  <article key={platform.platform} className={cx('fd-deck-card', isProxy && 'has-proxy')} data-overview-card={platform.platform}>
                    <div className="fd-deck-head">
                      <button type="button" className="fd-deck-brand" onClick={() => onSelectPlatform(platform.platform)}>
                        <PlatformBrandSlot platform={platform.platform} size={18} className="fd-brand-tile" />
                        <span className="fd-brand-meta"><strong>{platform.displayName}</strong><small>{PLATFORM_VISUAL_META[platform.platform].clientHint}</small></span>
                      </button>
                      <div className="fd-deck-head-right">
                        {isProxy && platform.proxy.canDecouple ? (
                          <button type="button" className="fd-status-chip is-amber" disabled={decouplingPlatform === platform.platform} onClick={() => onDecoupleProxy(platform.platform)} title={t('accountSwitch.actions.decoupleProxy')}>
                            <Unplug size={12} aria-hidden="true" /><span>{t('accountSwitch.actions.decoupleProxy')}</span>
                          </button>
                        ) : (
                          <span className="fd-status-chip is-emerald"><i className="fd-live-dot" aria-hidden="true" /><span>{t('accountSwitch.status.direct')}</span></span>
                        )}
                        <button type="button" className="fd-ghost-icon" disabled={isRefreshing} title={t('accountSwitch.actions.refreshQuota')} aria-label={t('accountSwitch.actions.refreshQuota')} onClick={() => onRefreshPlatformQuota(platform.platform)}>
                          <RotateCw size={13} className={isRefreshing ? 'spin' : ''} aria-hidden="true" />
                        </button>
                      </div>
                    </div>

                    {activeAccount ? (
                      <div className="fd-active-spotlight">
                        <div className="fd-spotlight-top">
                          <span className="fd-active-dot" aria-hidden="true" />
                          <span className="fd-spotlight-email" title={mask.text(activeAccount.label)}>{mask.text(activeAccount.label)}</span>
                          <CopyMiniButton copied={copiedAccountId === activeAccount.id} onClick={() => onCopyAccount(activeAccount)} t={t} />
                          <TierPill planType={activeAccount.planType} />
                        </div>
                        <QuotaMeterGrid metrics={activeAccount.lastQuota?.metrics.slice(0, 2) ?? []} locale={locale} t={t} resetPrefix="↻ " />
                        <AccountExpiryStack account={activeAccount} locale={locale} t={t} refreshing={isRefreshing} onRefresh={() => onRefreshPlatformQuota(platform.platform, [activeAccount.id])} hideWhenNone />
                      </div>
                    ) : null}

                    <div className="fd-standby-section">
                      {standbyAccounts.length > 0 ? (
                        <>
                          <span className="fd-standby-heading">{t('accountSwitch.overview.standbyPool')}</span>
                          <div className="fd-standby-list">
                            {standbyAccounts.slice(0, 2).map((candidate) => {
                              const avg = averageRemainingQuota(candidate);
                              const firstPct = candidate.lastQuota?.metrics[0]?.remainingPercent;
                              return (
                                <div key={candidate.id} className="fd-standby-row" data-standby-account={candidate.id}>
                                  <span className="fd-standby-email" title={mask.text(candidate.label)}>{mask.text(candidate.label)}</span>
                                  <TierPill planType={candidate.planType} xs />
                                  {firstPct !== undefined && firstPct !== null ? (
                                    <span className={`fd-standby-pct tone-${avg >= 0 ? quotaTone(avg) : 'medium'}`}>{Math.round(firstPct)}%</span>
                                  ) : null}
                                  <SwitchCtaButton isActive={false} isSwitching={switchingAccountId === candidate.id} disabled={switchingAccountId !== null} onSwitch={(shift) => onQuickSwitch(platform.platform, candidate, shift)} t={t} />
                                </div>
                              );
                            })}
                          </div>
                        </>
                      ) : (
                        <div className="fd-standby-empty">
                          <span>{t('accountSwitch.overview.noRecommendation')}</span>
                          <button type="button" className="fd-text-action" onClick={() => onQuickAdd(platform.platform)}>
                            <Plus size={12} aria-hidden="true" /><span>{t('accountSwitch.actions.addAccount')}</span>
                          </button>
                        </div>
                      )}
                    </div>

                    <div className="fd-deck-foot">
                      <button type="button" className="fd-deck-manage-link" onClick={() => onSelectPlatform(platform.platform)}>
                        <span>{t('accountSwitch.overview.manageAll', { count: platform.accountCount })}</span>
                        <ArrowUpRight size={13} aria-hidden="true" />
                      </button>
                    </div>
                  </article>
                );
              })}
            </div>
          ) : null}

          {unconfiguredPlatforms.length > 0 ? (
            <section className="fd-available-section" aria-label={t('accountSwitch.overview.morePlatformsTitle')}>
              <div className="fd-available-header">
                <h2><span>{t('accountSwitch.overview.morePlatformsTitle')}</span><em>{unconfiguredPlatforms.length}</em></h2>
              </div>
              <div className="fd-available-grid">
                {unconfiguredPlatforms.map((item) => {
                  const hasLocal = item.localCredential.detected;
                  const isCapturing = capturingPlatformId === item.platform;
                  const localLabel = item.localCredential.label || item.localCredential.email;
                  const [statusTone, statusText] = hasLocal
                    ? ['ready', localLabel ? t('accountSwitch.overview.localReady', { label: mask.text(localLabel) }) : t('accountSwitch.overview.localReadyShort')]
                    : item.running
                      ? ['installed', t('accountSwitch.overview.statusRunning')]
                      : item.installed
                        ? ['installed', t('accountSwitch.status.installed')]
                        : ['muted', t('accountSwitch.status.notInstalled')];
                  return (
                    <article
                      key={item.platform}
                      data-available-platform={item.platform}
                      data-platform-id={item.platform}
                      className={cx('fd-available-card', hasLocal && 'has-local', !item.installed && !hasLocal && 'is-uninstalled')}
                    >
                      <button type="button" className="fd-available-brand" title={t('accountSwitch.overview.openPlatformHint', { platform: item.displayName })} onClick={() => onSelectPlatform(item.platform)}>
                        <PlatformBrandSlot platform={item.platform} size={17} className="fd-available-tile" />
                        <span className="fd-available-meta"><strong>{item.displayName}</strong><small>{PLATFORM_VISUAL_META[item.platform].clientHint}</small></span>
                      </button>
                      <div className="fd-available-foot">
                        <span className={`fd-available-status is-${statusTone}`} title={statusText}><i className="fd-available-dot" aria-hidden="true" /><span>{statusText}</span></span>
                        <div className="fd-available-actions">
                          {hasLocal ? (
                            <>
                              <BusyButton
                                busy={isCapturing}
                                disabled={capturingPlatformId !== null}
                                className="fd-available-cta is-capture"
                                spinnerSize={12}
                                icon={<Download size={12} aria-hidden="true" />}
                                label={t(isCapturing ? 'accountSwitch.overview.capturing' : 'accountSwitch.overview.quickCapture')}
                                onClick={() => onQuickCaptureLocal(item.platform)}
                              />
                              <button type="button" className="fd-available-more-add" title={t('accountSwitch.actions.addAccount')} aria-label={t('accountSwitch.actions.addAccount')} onClick={() => onQuickAdd(item.platform, preferredAddTab(item))}>
                                <Plus size={13} aria-hidden="true" />
                              </button>
                            </>
                          ) : (
                            <button type="button" className="fd-available-cta" onClick={() => onQuickAdd(item.platform, preferredAddTab(item))}>
                              <Plus size={12} aria-hidden="true" /><span>{t('accountSwitch.overview.addShort')}</span>
                            </button>
                          )}
                        </div>
                      </div>
                    </article>
                  );
                })}
              </div>
            </section>
          ) : null}
        </>
      )}
    </div>
  );
}
