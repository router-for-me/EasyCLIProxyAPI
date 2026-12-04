import { Notice } from '../components/Notice';
import { copyTextToClipboard } from '../services/clipboard';
import { onConfigFilesChanged } from '../services/events';
import { restartCoreProcess, startCoreProcess, stopCoreProcess } from '../services/coreLifecycle';
import { getCoreConfigSettings, getCoreTlsSettings } from '../services/coreSettings';
import { selectedRemoteEndpoint } from '../services/remoteCpa';
import { getGuiSettings } from '../services/appSettings';
import { lazy, Suspense, useEffect, useRef, useState } from 'react';
import { getVersion } from '../services/platform';
import { Download, LoaderCircle, Play, RefreshCw, RotateCw, Square } from 'lucide-react';
import { useCoreRuntime } from '../coreRuntime';
import {
  clientApiProfiles,
  formatListenAddress,
  isWildcardListenHost,
} from '../services/clientAccess';
import { getLanIpv4 } from '../services/settingsNavigation';
import { useI18n } from '../i18n';
import { useAppUpdate } from '../appUpdate';
import { FloatingNotice, useAppNotice } from '../appNotice';
import { HomeAccessPanel } from './HomeAccessPanel';
import { HomeOverviewCards } from './HomeOverviewCards';
import { RoutingPanel } from '../components/routing/RoutingPanel';
import { CoreHealthPanel } from './CoreHealthPanel';
import { ModelCatalogRefreshButton } from '../components/ModelCatalogRefreshButton';
import { useHomeOverview } from './useHomeOverview';
import './HomeDashboard.css';

const VersionManagementPage = lazy(() =>
  import('./VersionManagementPage').then((m) => ({ default: m.VersionManagementPage })),
);

function formatAppVersion(version: string) {
  const resolvedVersion = version.trim();
  return resolvedVersion.startsWith('v') ? resolvedVersion : `v${resolvedVersion}`;
}

type CoreProcessCommand = 'start_core_process' | 'stop_core_process' | 'restart_core_process';

export type KernelView = 'home' | 'versions';

function VersionLoadingFallback() {
  const { t } = useI18n();
  return <p role="status">{t('common.loading')}</p>;
}

export function KernelPage({ view = 'home' }: { view?: KernelView }) {
  if (view === 'versions') {
    return (
      <Suspense fallback={<VersionLoadingFallback />}>
        <VersionManagementPage />
      </Suspense>
    );
  }

  const { t } = useI18n();
  const { info: appUpdate } = useAppUpdate();
  const {
    status: coreStatus,
    statusError,
    refreshStatus,
    publishStatus,
  } = useCoreRuntime();

  const [installedAppVersion, setInstalledAppVersion] = useState('');
  const [listenHost, setListenHost] = useState('127.0.0.1');
  const [customPort, setCustomPort] = useState('8317');
  const [processBusy, setProcessBusy] = useState(false);
  const processFeedback = useAppNotice();
  const { showNotice: showProcessNotice, clearNotice: clearProcessNotice } = processFeedback;
  const copyFeedback = useAppNotice();
  const [copiedApiField, setCopiedApiField] = useState('');
  const [homeApiKey, setHomeApiKey] = useState<string | null | undefined>(undefined);
  const [homeApiKeyError, setHomeApiKeyError] = useState(false);
  const [configRevision, setConfigRevision] = useState(0);
  const [tlsEnabled, setTlsEnabled] = useState(false);
  const [lanIpv4, setLanIpv4] = useState<string | null | undefined>(undefined);
  const [quickStartDismissed, setQuickStartDismissed] = useState(false);

  const savedPortRef = useRef(8317);
  const copiedApiTimerRef = useRef<number | null>(null);

  useEffect(() => {
    let disposed = false;
    let unlistenConfig: (() => void) | null = null;

    void onConfigFilesChanged((event) => {
      if (disposed) return;
      // 仅当核心或 GUI 配置文件变更（或事件未标注来源）时刷新内核上下文，避免外部 Agent 配置写入误中断健康监测
      if (event.payload?.affectsCoreConfig === false) return;
      setConfigRevision((value) => value + 1);
      void loadGuiSettings();
      void loadTlsSettings();
      void refreshStatus();
      void loadHomeApiKey();
    }).then((stop) => {
      if (disposed) stop();
      else unlistenConfig = stop;
    });

    loadGuiSettings();
    void loadTlsSettings();
    void getVersion()
      .then((version) => {
        if (!disposed) setInstalledAppVersion(version);
      })
      .catch(() => undefined);
    void loadHomeApiKey();

    return () => {
      disposed = true;
      unlistenConfig?.();
      if (copiedApiTimerRef.current !== null) {
        window.clearTimeout(copiedApiTimerRef.current);
      }
    };
  }, []);

  const runCoreProcessCommand = async (command: CoreProcessCommand) => {
    const actionLabel =
      command === 'start_core_process'
        ? t('kernel.action.start')
        : command === 'stop_core_process'
          ? t('kernel.action.stop')
          : t('kernel.action.restart');
    setProcessBusy(true);
    clearProcessNotice();

    try {
      const result = await (command === 'start_core_process'
        ? startCoreProcess()
        : command === 'stop_core_process'
          ? stopCoreProcess()
          : restartCoreProcess());
      publishStatus(result);
      if (command === 'restart_core_process') {
        showProcessNotice({ key: 'kernel.notice.restarted' }, 'success');
      }
      return true;
    } catch (error) {
      const errorMessage = String(error);
      await refreshStatus();
      showProcessNotice(
        { key: 'kernel.notice.actionFailed', variables: { action: actionLabel, error: errorMessage } },
        'error',
      );
      return false;
    } finally {
      setProcessBusy(false);
    }
  };

  const loadGuiSettings = async () => {
    try {
      const settings = selectedRemoteEndpoint() ? await getCoreConfigSettings() : await getGuiSettings();
      setListenHost(settings.host);
      setCustomPort(String(settings.port));
      savedPortRef.current = settings.port;
    } catch {}
  };

  const loadHomeApiKey = async () => {
    try {
      const settings = await getCoreConfigSettings();
      setHomeApiKey(settings.apiKeys[0]?.apiKey ?? null);
      setHomeApiKeyError(false);
    } catch {
      setHomeApiKey(undefined);
      setHomeApiKeyError(true);
    }
  };

  const loadTlsSettings = async () => {
    try {
      const settings = await getCoreTlsSettings();
      setTlsEnabled(settings.enabled);
    } catch {
      setTlsEnabled(false);
    }
  };

  const copyApiValue = async (value: string, field: string) => {
    copyFeedback.clearNotice();
    try {
      await copyTextToClipboard(value);
      setCopiedApiField(field);
      if (copiedApiTimerRef.current !== null) {
        window.clearTimeout(copiedApiTimerRef.current);
      }
      copiedApiTimerRef.current = window.setTimeout(() => {
        setCopiedApiField('');
        copiedApiTimerRef.current = null;
      }, 1800);
    } catch {
      copyFeedback.showNotice({ key: 'kernel.notice.copyFailed' }, 'error');
    }
  };

  const currentVersion = coreStatus?.currentVersion ?? '';
  const externalEndpoint = selectedRemoteEndpoint();
  const wildcardListen = !externalEndpoint && isWildcardListenHost(listenHost);

  useEffect(() => {
    if (!wildcardListen) {
      setLanIpv4(null);
      return;
    }
    let disposed = false;
    setLanIpv4(undefined);
    void getLanIpv4()
      .then((detected) => {
        if (!disposed) setLanIpv4(detected);
      })
      .catch(() => {
        if (!disposed) setLanIpv4(null);
      });
    return () => {
      disposed = true;
    };
  }, [wildcardListen, configRevision]);
  const coreInstalled = Boolean(coreStatus?.installed);
  const coreRunning = Boolean(coreStatus?.running);
  const coreReady = Boolean(coreStatus?.ready);
  const recovery = coreStatus?.recovery;
  const recovering = recovery?.phase === 'waiting' || recovery?.phase === 'restarting';
  const canStop = coreRunning || recovering;
  const coreProcessBusy = processBusy || Boolean(coreStatus?.starting) || recovery?.phase === 'restarting';

  const statusTone = statusError || recovery?.phase === 'failed' ? 'error' : coreProcessBusy || recovering ? 'pending' : coreRunning ? 'success' : 'neutral';
  const statusLabel = statusError
    ? t('common.detectionFailed')
    : !coreStatus
      ? t('common.detecting')
      : recovering
        ? t('kernel.recovery.recovering')
        : recovery?.phase === 'failed'
          ? t('kernel.recovery.failed')
          : coreProcessBusy
            ? t('common.processing')
            : coreRunning
              ? t('kernel.status.running')
              : t(coreInstalled ? 'kernel.status.stopped' : 'kernel.status.notInstalled');

  const resolvedAppVersion = appUpdate?.currentVersion || installedAppVersion;
  const currentAppVersion = resolvedAppVersion
    ? formatAppVersion(resolvedAppVersion)
    : t('common.detecting');

  const apiPort = Number(customPort);
  const effectivePort = Number.isInteger(apiPort) && apiPort >= 1 && apiPort <= 65535
    ? apiPort
    : savedPortRef.current;
  const apiProfiles = clientApiProfiles(
    effectivePort,
    tlsEnabled,
    listenHost,
    lanIpv4 ?? null,
  );
  const healthContext = [listenHost, customPort, tlsEnabled, coreStatus?.processId, configRevision].join(':');
  const overview = useHomeOverview(coreReady, healthContext);
  const navigateToPage = (pageId: string, configTab?: string) => {
    if (configTab) {
      try {
        window.sessionStorage.setItem('cpa-gui.config-initial-subpage', configTab);
      } catch {
        /* ignore storage failures */
      }
    }
    window.dispatchEvent(new CustomEvent('app:navigate', { detail: pageId }));
  };
  const coldStartPriority = !externalEndpoint && Boolean(coreStatus) && !coreReady;
  const showQuickStart =
    coreReady
    && !overview.loading
    && overview.snapshot !== null
    && (overview.snapshot.credentials?.total ?? 0) === 0
    && (overview.snapshot.providerKeys ?? 0) === 0
    && !quickStartDismissed;

  const topGrid = (
    <div className="home-top-grid">
      {externalEndpoint ? <div className="panel surface-panel control-panel">
        <div className="panel-heading home-panel-heading">
          <h2 id="home-cpa-runtime" tabIndex={-1}>{t('home.runtime.externalTitle')}</h2>
          <button type="button" className="icon-button quiet ghost small-button" onClick={() => void refreshStatus()} title={t('home.runtime.checkConnection')} aria-label={t('home.runtime.checkConnection')}><RefreshCw size={15} aria-hidden="true" /></button>
        </div>
        <dl className="panel-detail-grid home-runtime-details">
          <div className="panel-detail-row"><dt>{t('remote.endpoint')}</dt><dd>{externalEndpoint}</dd></div>
          <div className="panel-detail-row"><dt>{t('home.runtime.connectionStatus')}</dt><dd>
            <span role="status" className={`home-runtime-state ${statusError ? 'error' : coreReady ? 'success' : 'pending'}`}>
              <span className="home-runtime-dot" aria-hidden="true" />
              {t(statusError ? 'home.runtime.connectionFailed' : coreReady ? 'remote.apiReady' : 'common.detecting')}
            </span>
          </dd></div>
        </dl>
        <Notice tone={statusError ? 'warn' : 'info'} variant="text" className="home-runtime-message">{t(statusError ? 'home.runtime.checkEndpointHint' : 'home.runtime.externalHint')}</Notice>
      </div> : <div className="panel surface-panel control-panel">
        <div className="panel-heading home-panel-heading">
          <div>
            <h2 id="home-cpa-runtime" tabIndex={-1}>{t('kernel.control.title')}</h2>
            {!coreStatus || !coreInstalled ? (
              <p>{t(!coreStatus ? (statusError ? 'home.runtime.unknown' : 'home.runtime.checking') : 'home.runtime.notInstalled')}</p>
            ) : null}
          </div>
          <button type="button" className="icon-button quiet ghost small-button" disabled={coreProcessBusy} onClick={() => void refreshStatus()} title={t('kernel.control.refresh')} aria-label={t('kernel.control.refresh')}><RefreshCw size={15} aria-hidden="true" /></button>
        </div>
        <dl className="panel-detail-grid home-runtime-details">
          <div className="panel-detail-row" data-runtime="installation">
            <dt>{t('kernel.control.installStatus')}</dt>
            <dd>{coreStatus ? t(coreInstalled ? 'kernel.control.installed' : 'kernel.status.notInstalled') : t(statusError ? 'common.detectionFailed' : 'common.detecting')}</dd>
          </div>
          <div className="panel-detail-row" data-runtime="status">
            <dt>{t('kernel.control.runStatus')}</dt>
            <dd><span className={`home-runtime-state ${statusTone}`} role="status" title={statusError || undefined}>
              {coreProcessBusy ? <LoaderCircle size={12} className="spin" aria-hidden="true" /> : <span className="home-runtime-dot" aria-hidden="true" />}
              {statusLabel}
            </span></dd>
          </div>
          <div className="panel-detail-row">
            <dt>{t('kernel.overview.coreVersion')}</dt>
            <dd>
              <span className="mono-tag">
                {currentVersion
                  || (!coreStatus ? (statusError ? '—' : t('common.detecting')) : coreInstalled ? t('common.unavailable') : t('kernel.status.notInstalled'))}
              </span>
            </dd>
          </div>
          <div className="panel-detail-row">
            <dt>{t('kernel.overview.appVersion')}</dt>
            <dd><span className="mono-tag">{currentAppVersion}</span></dd>
          </div>
          <div className="panel-detail-row">
            <dt>{t('kernel.control.pid')}</dt>
            <dd><span className="mono-tag">{coreStatus?.processId || (coreStatus ? t('kernel.control.noPid') : '—')}</span></dd>
          </div>
          <div className="panel-detail-row">
            <dt>{t('home.runtime.listenAddress')}</dt>
            <dd><span className="mono-tag">{formatListenAddress(listenHost, effectivePort)}</span></dd>
          </div>
        </dl>
        {statusError && <Notice tone="error" variant="text" className="home-runtime-message"
          action={<button type="button" className="link-button home-inline-link" onClick={() => navigateToPage('config', 'diagnostics')}>{t('ui.ux.homeViewLogs')}</button>}>
          <p>{t('home.runtime.unknownHint')}</p>
          <details><summary>{t('home.runtime.errorDetails')}</summary><p>{statusError}</p></details>
        </Notice>}
        {!statusError && !coreStatus && <div className="home-runtime-message" aria-hidden="true" />}
        {!statusError && coreStatus && !coreInstalled && <Notice tone="info" variant="text" className="home-runtime-message">{t('home.runtime.installHint')}</Notice>}
        {recovery && <Notice tone={recovery.phase === 'failed' ? 'error' : 'warn'} variant="text"
          action={recovery.phase === 'failed' ? <button type="button" className="link-button home-inline-link" onClick={() => navigateToPage('config', 'diagnostics')}>{t('ui.ux.homeViewLogs')}</button> : undefined}>
          <p>{t(recovery.phase === 'failed' ? 'kernel.recovery.failedHint' : recovery.phase === 'waiting' ? 'kernel.recovery.waitingHint' : 'kernel.recovery.restartingHint', { attempt: recovery.attempt, seconds: recovery.delaySeconds })}</p>
          {recovery.detail && <details><summary>{t('kernel.recovery.details')}</summary><p>{recovery.detail}</p></details>}
        </Notice>}

        <div className="button-row panel-action-row control-action-row">
          {statusError ? <button type="button" className="primary-button" disabled={coreProcessBusy} onClick={() => void refreshStatus()}>
            <RefreshCw size={14} aria-hidden="true" />
            {t('common.retry')}
          </button> : coreStatus && !coreInstalled ? <button type="button" className="primary-button" onClick={() => navigateToPage('versions')}>
            <Download size={14} aria-hidden="true" />
            {t('home.runtime.installAction')}
          </button> : <button
            type="button"
            className={canStop ? 'danger-button home-runtime-stop' : 'primary-button'}
            disabled={!coreInstalled || coreProcessBusy}
            onClick={() =>
              void runCoreProcessCommand(
                canStop ? 'stop_core_process' : 'start_core_process',
              )
            }
          >
            {canStop ? <Square size={13} aria-hidden="true" /> : <Play size={14} aria-hidden="true" />}
            {coreProcessBusy ? t('common.processing') : canStop ? t('kernel.action.stop') : t('kernel.action.start')}
          </button>}
          <button
            type="button"
            className="secondary-button"
            disabled={!coreInstalled || !coreRunning || coreProcessBusy}
            onClick={() =>
              void runCoreProcessCommand('restart_core_process')
            }
          >
            <RotateCw size={14} aria-hidden="true" />
            {t('kernel.action.restart')}
          </button>
        </div>
        <FloatingNotice key={processFeedback.revision} notice={processFeedback.notice} onDismiss={processFeedback.clearNotice} />
      </div>}
      <HomeAccessPanel
        profiles={apiProfiles} apiKey={homeApiKey} keyError={homeApiKeyError}
        ready={coreReady} lanDetecting={wildcardListen && lanIpv4 === undefined}
        copiedField={copiedApiField} onCopy={copyApiValue}
      />
    </div>
  );

  return (
    <section className="page kernel-page home-page home-dashboard" aria-label={t('app.nav.home')}>
      {showQuickStart ? (
        <Notice
          tone="info"
          variant="box"
          className="home-quickstart-strip"
          onDismiss={() => setQuickStartDismissed(true)}
          action={(
            <div className="home-quickstart-actions">
              <button type="button" className="primary-button compact-button" onClick={() => navigateToPage('easy')}>
                {t('ui.ux.homeQuickStartEasy')}
              </button>
              <button type="button" className="secondary-button compact-button" onClick={() => navigateToPage('oauth')}>
                {t('ui.ux.homeQuickStartOAuth')}
              </button>
              <button type="button" className="secondary-button compact-button" onClick={() => navigateToPage('api')}>
                {t('ui.ux.homeQuickStartApi')}
              </button>
            </div>
          )}
        >
          <span>{t('ui.ux.homeQuickStartTitle')}</span>
        </Notice>
      ) : null}
      {coldStartPriority ? topGrid : null}
      <HomeOverviewCards
        snapshot={overview.snapshot}
        usageRange={overview.usageRange}
        loading={overview.loading}
        coreReady={coreReady}
        onRefresh={overview.refresh}
        onNavigate={(pageId) => navigateToPage(pageId)}
        actions={<>
          <ModelCatalogRefreshButton key={`${coreReady}:${healthContext}`} disabled={!coreReady || coreProcessBusy || overview.loading} onRefreshed={overview.refresh} />
          <CoreHealthPanel compact
            coreReady={coreReady} models={overview.snapshot?.models ?? []}
            modelsLoading={overview.loading}
            modelsError={overview.snapshot?.errors.models ?? ''}
            onRefreshModels={overview.refresh} contextKey={healthContext}
          />
        </>}
      />
      <RoutingPanel coreReady={coreReady} />
      {!coldStartPriority ? topGrid : null}
      <FloatingNotice key={copyFeedback.revision} notice={copyFeedback.notice} onDismiss={copyFeedback.clearNotice} />
    </section>
  );
}
