import { useCallback, useEffect, useState } from 'react';
import { Activity, Database, RefreshCw } from 'lucide-react';
import { MessageNotice } from '../appNotice';
import { useConfirmation } from '../components/ConfirmationDialog';
import { Notice } from '../components/Notice';
import { PageHeader } from '../components/PageHeader';
import { Select } from '../components/Select';
import { Tabs } from '../components/Tabs';
import { getCurrentLocale, useI18n } from '../i18n';
import { clearAgentUsageHistory, getAgentUsageStorage, syncAgentUsage, type AgentUsageStorage } from '../services/agentUsage';
import {
  AGENT_USAGE_INTERVAL_LABEL_KEYS,
  AGENT_USAGE_REFRESH_INTERVALS,
  dismissAgentUsageAutoSyncNotice,
  isAgentUsageAutoSyncNoticeDismissed,
  loadAgentUsageRefreshInterval,
  saveAgentUsageRefreshInterval,
  shouldShowAgentUsageAutoSyncHint,
  type AgentUsageRefreshInterval,
} from '../services/agentUsagePreferences';
import { usagePreferences } from '../services/usagePreferences';
import { formatCachedDate, formatCachedNumber } from '../services/intlCache';
import { AgentUsageView } from './AgentUsageView';

type AgentUsagePageTab = 'overview' | 'storage';

const INT_OPTS: Intl.NumberFormatOptions = {};
const DT_SHORT_OPTS: Intl.DateTimeFormatOptions = { dateStyle: 'short', timeStyle: 'short' };

const formatStorageBytes = (value: number) => {
  const bytes = Number.isFinite(value) ? Math.max(0, value) : 0;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
};

export function AgentUsagePage() {
  const { t } = useI18n();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [tab, setTab] = useState<AgentUsagePageTab>(() => {
    try {
      if (window.sessionStorage.getItem('cpa-gui.agent-usage-initial-tab') === 'storage') {
        window.sessionStorage.removeItem('cpa-gui.agent-usage-initial-tab');
        return 'storage';
      }
    } catch {}
    return 'overview';
  });
  const [refreshKey, setRefreshKey] = useState(0);
  const [loading, setLoading] = useState(false);
  const [agentStorage, setAgentStorage] = useState<AgentUsageStorage | null>(null);
  const [agentSyncing, setAgentSyncing] = useState(false);
  const [agentNotice, setAgentNotice] = useState('');
  const [storageError, setStorageError] = useState('');
  const [agentInterval, setAgentInterval] = useState<AgentUsageRefreshInterval>(loadAgentUsageRefreshInterval);

  const loadStorage = useCallback(async () => {
    try { setAgentStorage(await getAgentUsageStorage()); } catch {}
  }, []);
  useEffect(() => { if (tab === 'storage') void loadStorage(); }, [tab, loadStorage]);
  useEffect(() => usagePreferences.subscribe(() => {
    setAgentInterval(loadAgentUsageRefreshInterval());
  }), []);
  useEffect(() => {
    const onTab = (event: Event) => {
      const detail = (event as CustomEvent<AgentUsagePageTab>).detail;
      if (detail === 'overview' || detail === 'storage') {
        try { window.sessionStorage.removeItem('cpa-gui.agent-usage-initial-tab'); } catch {}
        setTab(detail);
      }
    };
    window.addEventListener('cpa:agent-usage-tab', onTab);
    return () => window.removeEventListener('cpa:agent-usage-tab', onTab);
  }, []);
  useEffect(() => {
    if (tab === 'storage' && shouldShowAgentUsageAutoSyncHint(agentInterval) && !isAgentUsageAutoSyncNoticeDismissed()) {
      dismissAgentUsageAutoSyncNotice();
    }
  }, [tab, agentInterval]);

  const changeInterval = (value: string) => {
    const next = Number(value) as AgentUsageRefreshInterval;
    if (!AGENT_USAGE_REFRESH_INTERVALS.includes(next)) return;
    setAgentInterval(next);
    saveAgentUsageRefreshInterval(next);
    if (next === 0) dismissAgentUsageAutoSyncNotice();
  };

  const disableAutoSync = () => {
    setAgentInterval(0);
    saveAgentUsageRefreshInterval(0);
    dismissAgentUsageAutoSyncNotice();
    setAgentNotice(t('usage.agentUsage.autoSyncNotice.disabledToast'));
  };

  const runStorageAction = async (task: () => Promise<unknown>, notice?: string) => {
    setAgentSyncing(true); setStorageError(''); setAgentNotice('');
    try {
      await task();
      setAgentStorage(await getAgentUsageStorage());
      if (notice) setAgentNotice(notice);
      setRefreshKey((k) => k + 1);
    } catch (e) { setStorageError(String(e)); } finally { setAgentSyncing(false); }
  };

  const clearHistory = async () => {
    if (!await askConfirmation({ title: t('usage.dataManagement.agentStorageClearConfirmTitle'), message: t('usage.dataManagement.agentStorageClearConfirm') })) return;
    await runStorageAction(clearAgentUsageHistory, t('usage.dataManagement.agentStorageCleared'));
  };

  const locale = getCurrentLocale();

  return (
    <section className="page management-page usage-records-page agent-usage-standalone-page" aria-label={t('app.nav.agentUsage')}>
      {confirmationDialog}
      <PageHeader
        className="usage-topbar" navClassName="usage-page-navigation" actionsClassName="usage-topbar-actions" title={t('app.nav.agentUsage')} hideTitleVisually
        tabs={(
          <Tabs className="usage-tabs secondary-page-tabs" aria-label={t('app.nav.agentUsage')} value={tab} onChange={setTab}
            items={[
              { value: 'overview', id: 'agent-usage-tab-overview', panelId: 'agent-usage-tab-panel', label: <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}><Activity size={14} aria-hidden="true" />{t('app.nav.agentUsage')}</span> },
              { value: 'storage', id: 'agent-usage-tab-storage', panelId: 'agent-usage-tab-panel', label: <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}><Database size={14} aria-hidden="true" />{t('usage.dataManagement.agentStorageTitle')}</span> },
            ]} />
        )}
        actions={(
          <>
            <button type="button" className="link-button muted" title={t('ui.ux.usageScopeAgent')} onClick={() => window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'usage-records' }))}>{t('ui.ux.usageSwitchToProxy')}</button>
            <button type="button" className="icon-button quiet usage-refresh-btn" onClick={() => (tab === 'overview' ? setRefreshKey((c) => c + 1) : void loadStorage())} disabled={loading || agentSyncing} title={t('usage.refresh')} aria-label={t('usage.refresh')}>
              <RefreshCw size={15} className={loading || agentSyncing ? 'spin' : ''} />
            </button>
          </>
        )}
      />

      <div className="usage-tab-panel" id="agent-usage-tab-panel" role="tabpanel" aria-labelledby={`agent-usage-tab-${tab}`}>
        {tab === 'overview' ? <AgentUsageView refreshKey={refreshKey} onLoadingChange={setLoading} /> : (
          <section className="panel surface-card usage-data-management-panel">
            {storageError ? <MessageNotice message={storageError} onDismiss={() => setStorageError('')} /> : null}
            {agentNotice ? <MessageNotice tone="success" message={agentNotice} onDismiss={() => setAgentNotice('')} /> : null}
            <div className="surface-card usage-data-management-action agent-usage-storage-action">
              <div>
                <strong>{t('usage.dataManagement.agentStorageTitle')}</strong>
                <span>{t('usage.dataManagement.agentStorageDescription')}</span>
                <small>
                  {[
                    agentStorage ? t('usage.dataManagement.agentStorageCurrent', {
                      size: formatStorageBytes(agentStorage.databaseSizeBytes),
                      daily: formatCachedNumber(locale, agentStorage.dailyRows, INT_OPTS),
                      hourly: formatCachedNumber(locale, agentStorage.hourlyRows, INT_OPTS),
                    }) : '',
                    (() => {
                      const d = agentStorage?.lastSyncAt ? new Date(agentStorage.lastSyncAt) : null;
                      return d && !Number.isNaN(d.getTime())
                        ? t('usage.dataManagement.agentStorageLastSync', { time: formatCachedDate(locale, d, DT_SHORT_OPTS) })
                        : t('usage.dataManagement.agentStorageNeverSynced');
                    })(),
                  ].filter(Boolean).join(' · ')}
                </small>
              </div>
              <div className="usage-storage-limit-editor">
                <label className="agent-usage-interval-setting">
                  <span>{t('usage.dataManagement.agentStorageInterval')}</span>
                  <Select value={agentInterval} onChange={(e) => changeInterval(e.currentTarget.value)}>
                    {AGENT_USAGE_REFRESH_INTERVALS.map((interval) => <option key={interval} value={interval}>{t(AGENT_USAGE_INTERVAL_LABEL_KEYS[interval])}</option>)}
                  </Select>
                </label>
                <button type="button" className="primary-button" onClick={() => void runStorageAction(syncAgentUsage)} disabled={agentSyncing}>
                  {t(agentSyncing ? 'usage.dataManagement.agentStorageSyncing' : 'usage.dataManagement.agentStorageSync')}
                </button>
                <button type="button" className="secondary-button" onClick={() => void clearHistory()} disabled={agentSyncing}>{t('usage.dataManagement.agentStorageClear')}</button>
              </div>
            </div>
            {shouldShowAgentUsageAutoSyncHint(agentInterval) ? (
              <Notice
                tone="warn"
                variant="box"
                className="agent-usage-storage-auto-sync-notice"
                title={t('usage.agentUsage.autoSyncNotice.title')}
                action={(
                  <button
                    type="button"
                    className="secondary-button compact-button"
                    onClick={disableAutoSync}
                  >
                    {t('usage.agentUsage.autoSyncNotice.disable')}
                  </button>
                )}
              >
                <p>{t('usage.agentUsage.autoSyncNotice.storageBody', { interval: t(AGENT_USAGE_INTERVAL_LABEL_KEYS[agentInterval]) })}</p>
              </Notice>
            ) : null}
          </section>
        )}
      </div>
    </section>
  );
}
