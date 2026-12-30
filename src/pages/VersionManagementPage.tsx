import { useEffect, useRef, useState } from 'react';
import { Check, Download, ExternalLink, Layers, LoaderCircle, Package, Play, RefreshCw, Trash2, X } from 'lucide-react';
import { FloatingNotice, MessageNotice, publishGlobalNotice, useAppNotice } from '../appNotice';
import { useAppUpdate } from '../appUpdate';
import { AppReleaseNotes } from '../components/AppReleaseNotes';
import { AutoUpdatePanel } from '../components/AutoUpdatePanel';
import { Dialog } from '../components/Dialog';
import { Notice } from '../components/Notice';
import { SelectMenu, type SelectMenuOption } from '../components/SelectMenu';
import { useCoreRuntime } from '../coreRuntime';
import { useCoreUpdate } from '../coreUpdate';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { openExternalUrl } from '../services/appSettings';
import type { AppUpdateInfo } from '../services/appUpdates';
import { startCoreProcess } from '../services/coreLifecycle';
import {
  addCustomDownloadMirror, cancelCoreInstall, detectBundledCore, getCoreInstallTask, getVersionSourceSettings,
  installBundledCore, installCoreVersion, listCoreVersions, removeCustomDownloadMirror, setDownloadSource,
  type BundledCoreInfo, type CoreInstallResult, type CoreInstallTask, type CoreVersionOption,
  type VersionDownloadSource, type VersionSourceSettings,
} from '../services/coreVersions';
import { onConfigFilesChanged, onCoreInstallProgress } from '../services/events';
import { getVersion, useRuntimeCapabilities } from '../services/platform';
import { selectedRemoteEndpoint } from '../services/remoteCpa';
import { createVersionManagementVisitTracker } from '../services/versionManagementVisits';
import '../styles/versions-page.css';
import '../styles/responsive-settings.css';

export type { CoreInstallResult, CoreInstallTask, VersionDownloadSource, VersionSourceSettings } from '../services/coreVersions';
export type MessageType = 'info' | 'success' | 'error';
export const APP_RELEASE_URL = 'https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest';
export const DEFAULT_VERSION_DOWNLOAD_SOURCE = 'github';

const UPDATE_PERMISSIONS_GUIDE = 'https://github.com/router-for-me/EasyCLIProxyAPI/blob/main/docs/headless-webui.md#webui-update-permissions';

const SOURCE_KEYS: Record<string, MessageKey> = {
  github: 'kernel.versions.source.github', gitcode: 'kernel.versions.source.gitcode',
  'gh-proxy': 'kernel.versions.source.ghProxy', 'gh-fast': 'kernel.versions.source.ghFast',
};
const UNSUPPORTED_KEYS: Record<string, MessageKey> = {
  'This application is not a portable version that supports automatic upgrades. Manually download the first supported version': 'appUpdate.unsupported.notPortable',
  'The update manifest does not include the current platform or architecture': 'appUpdate.unsupported.platformArch',
  'In-app self-update is disabled in headless WebUI mode; update the ecpa-web binary or container image instead': 'appUpdate.unsupported.webui',
  'In-app self-update requires a writable EasyCLIProxyAPI-web portable installation; update the binary or container image instead': 'appUpdate.unsupported.webuiPortable',
};
const PHASE_KEYS: Record<string, MessageKey> = {
  'Preparing download': 'kernel.phase.preparingDownload', Downloading: 'kernel.phase.downloading', Extracting: 'kernel.phase.extracting',
  'Preparing bundled kernel': 'kernel.phase.preparingBundled', 'Verify bundled kernel': 'kernel.phase.preparingBundled',
  'Extract bundled kernel': 'kernel.phase.preparingBundled', 'Installation complete': 'kernel.phase.completed',
  'Installation failed': 'kernel.phase.failed', Canceled: 'kernel.phase.cancelled',
};
const recordVisit = createVersionManagementVisitTracker();
const recordAppVisit = createVersionManagementVisitTracker();
type Translate = ReturnType<typeof useI18n>['t'];

const downloadSourceLabel = (src: VersionDownloadSource, t: Translate) => {
  if (!src.startsWith('custom:')) return t(SOURCE_KEYS[src] ?? 'kernel.versions.source.github');
  try { return `${t('kernel.versions.source.custom')} · ${new URL(src.slice(7)).host}`; }
  catch { return t('kernel.versions.source.custom'); }
};
export const resolveAppDownloadUrl = (info: Pick<AppUpdateInfo, 'downloadUrl' | 'releaseUrl'> | null | undefined) =>
  info?.downloadUrl?.trim() || info?.releaseUrl?.trim() || APP_RELEASE_URL;
export const displayAppVersion = (v: string) => (v.trim().startsWith('v') ? v.trim() : `v${v.trim()}`);
const localizePhase = (p: string, t: Translate) => {
  if (PHASE_KEYS[p]) return t(PHASE_KEYS[p]);
  if (p === 'Preparing to install the latest version') return t('kernel.install.installingLatest');
  const v = p.match(/^Preparing to install (.+)$/)?.[1];
  return v ? t('kernel.install.installingVersion', { version: v }) : p;
};
const formatBytes = (b: number) => b < 1024 ? `${b} B` : b < 1048576 ? `${(b / 1024).toFixed(1)} KB` : `${(b / 1048576).toFixed(1)} MB`;

export function VersionManagementPage() {
  const external = Boolean(selectedRemoteEndpoint());
  const capabilities = useRuntimeCapabilities();
  const isWebUiMode = capabilities.mode === 'webui';
  const { t } = useI18n();
  const { info: appUpdate, task: appUpdateTask, error: appUpdateError, checking: checkingApp, check: checkAppUpdate, reset: resetAppUpdate, requestInstall: requestAppUpdate } = useAppUpdate();
  const { status: coreStatus, refreshStatus, publishStatus } = useCoreRuntime();
  const { latest, error: latestError, checking: checkingLatest, hasUpdate: coreHasUpdate, check: checkLatest, reset: resetLatest } = useCoreUpdate();
  const feedback = useAppNotice();
  const { showNotice } = feedback;

  const [startingCore, setStartingCore] = useState(false);
  const [runtimeAppVer, setRuntimeAppVer] = useState(() => capabilities.appVersion || '');
  const [bundledCore, setBundledCore] = useState<BundledCoreInfo | null>(null);
  const [coreVersions, setCoreVersions] = useState<CoreVersionOption[]>([]);
  const [coreVersionsLoading, setCoreVersionsLoading] = useState(false);
  const [coreVersionsError, setCoreVersionsError] = useState('');
  const [selectedCoreVer, setSelectedCoreVer] = useState('');
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<CoreInstallTask | null>(null);
  const [installDialogOpen, setInstallDialogOpen] = useState(false);
  const [confirmState, setConfirmState] = useState<{ open: boolean; version: string; mode: 'selected' | 'latest' }>({ open: false, version: '', mode: 'latest' });
  const [cancellingInstall, setCancellingInstall] = useState(false);
  const [versionSource, setVersionSource] = useState<VersionSourceSettings | null>(null);
  const [sourceSaving, setSourceSaving] = useState(false);
  const [sourceError, setSourceError] = useState('');
  const [mirrorDraft, setMirrorDraft] = useState('');
  const [mirrorDialogOpen, setMirrorDialogOpen] = useState(false);
  const [versionDialogOpen, setVersionDialogOpen] = useState(false);

  const mirrorInputRef = useRef<HTMLInputElement>(null), doneKeyRef = useRef(''), manualInstallRef = useRef(false), visitRef = useRef({}), appVisitRef = useRef({});

  const resetProgressUi = () => { setInstallDialogOpen(false); setProgress(null); setCancellingInstall(false); };
  const showInstallDone = (res: CoreInstallResult, msg?: string | null) => {
    const key = `${res.version}\u0000${res.assetName}\u0000${res.binaryPath ?? ''}`;
    if (doneKeyRef.current === key) return;
    doneKeyRef.current = key;
    showNotice(msg || t('kernel.install.completed', { version: res.version }), 'success');
  };
  const applyInstallTask = (task: CoreInstallTask, showFinished = true, showCompletion = true) => {
    if (!task.running && !task.message && !task.result) { setInstalling(false); resetProgressUi(); return; }
    setInstalling(task.running);
    if (!task.running) setCancellingInstall(false);
    if (showCompletion && (task.running || showFinished)) { setProgress(task); setInstallDialogOpen(true); }
    else { setProgress(null); setInstallDialogOpen(false); }
    if (task.result) { if (showCompletion) showInstallDone(task.result, task.message); resetProgressUi(); void refreshStatus(); return; }
    if (task.message && !task.running) showNotice(task.message, task.phase === 'Installation failed' ? 'error' : 'info');
  };
  const loadSourceSettings = async () => {
    try { setVersionSource(await getVersionSourceSettings()); setSourceError(''); }
    catch (err) { setSourceError(String(err)); }
  };
  const loadCoreVersions = async () => {
    setCoreVersionsLoading(true);
    try { const vers = await listCoreVersions(); setCoreVersions(vers); setCoreVersionsError(''); setSelectedCoreVer(c => c || vers[0]?.version || ''); }
    catch (err) { setCoreVersionsError(String(err)); }
    finally { setCoreVersionsLoading(false); }
  };
  const updateVersionSource = async (source: VersionDownloadSource) => {
    setSourceSaving(true); setSourceError('');
    try {
      const settings = await setDownloadSource({ source });
      setVersionSource(settings); resetAppUpdate(); resetLatest(); void loadCoreVersions();
      showNotice({ key: 'kernel.versions.sourceSwitched', variables: { source: downloadSourceLabel(settings.source, t) } }, 'info');
    } catch (err) {
      await loadSourceSettings();
      setSourceError(t('kernel.versions.gitcodeSaveFailed', { error: String(err) }));
    } finally { setSourceSaving(false); }
  };
  const runMirrorOp = async (op: () => Promise<VersionSourceSettings>, okKey: MessageKey, errKey: MessageKey, onOk?: () => void) => {
    setSourceSaving(true); setSourceError('');
    try { setVersionSource(await op()); onOk?.(); showNotice({ key: okKey }, 'success'); }
    catch (err) { setSourceError(t(errKey, { error: String(err) })); }
    finally { setSourceSaving(false); }
  };
  const installCore = async (target: { kind: 'bundled' } | { kind: 'release'; version: string }) => {
    doneKeyRef.current = ''; manualInstallRef.current = true;
    setInstalling(true); setCancellingInstall(false); setInstallDialogOpen(true);
    setProgress({ running: true, cancellable: target.kind === 'release', phase: target.kind === 'bundled' ? 'Preparing bundled kernel' : 'Preparing download', downloaded: 0, total: null, percent: null, message: null, result: null });
    try {
      const res = target.kind === 'bundled' ? await installBundledCore() : await installCoreVersion({ version: target.version });
      showInstallDone(res, t(target.kind === 'bundled' ? 'kernel.install.bundledCompleted' : 'kernel.install.completed', { version: res.version }));
      manualInstallRef.current = false; resetProgressUi();
    } catch (err) {
      manualInstallRef.current = false;
      const msg = String(err), cancelled = /cancel/i.test(msg);
      showNotice(msg, cancelled ? 'info' : 'error');
      setProgress(cur => ({ running: false, cancellable: false, phase: cancelled ? 'Canceled' : 'Installation failed', downloaded: cur?.downloaded ?? 0, total: cur?.total ?? null, percent: cur?.percent ?? null, message: msg, result: null }));
    } finally { setInstalling(false); await refreshStatus(); }
  };
  const cancelInstall = async () => {
    if (cancellingInstall || !progress?.running || !progress.cancellable) return;
    setCancellingInstall(true);
    try { await cancelCoreInstall(); } catch (err) { setCancellingInstall(false); showNotice(String(err), 'error'); }
  };
  const openAppRelease = async (url?: string) => {
    try { await openExternalUrl({ url: url || appUpdate?.releaseUrl || APP_RELEASE_URL }); }
    catch (err) { showNotice({ key: 'kernel.error.openUpdate', variables: { error: String(err) } }, 'error'); }
  };

  useEffect(() => { if (!external && recordAppVisit(appVisitRef.current) && !checkingApp && !appUpdateTask.running) void checkAppUpdate(); }, [appUpdateTask.running, checkAppUpdate, checkingApp, external]);
  useEffect(() => { if (!external && recordVisit(visitRef.current) && !checkingLatest) void checkLatest(); }, [checkLatest, checkingLatest]);
  useEffect(() => {
    let disposed = false;
    const cleanups: (() => void)[] = [];
    const sub = (p: Promise<() => void>) => void p.then(stop => { if (disposed) stop(); else cleanups.push(stop); }).catch(() => undefined);
    if (!external) {
      sub(onCoreInstallProgress(e => { applyInstallTask(e.payload, manualInstallRef.current, manualInstallRef.current); if (!e.payload.running) manualInstallRef.current = false; }));
      void getCoreInstallTask().then(task => applyInstallTask(task, false, false)).catch(() => undefined);
      void loadCoreVersions();
      void detectBundledCore().then(info => { if (!disposed) setBundledCore(info); }).catch(() => undefined);
    }
    sub(onConfigFilesChanged(() => { if (!disposed) { void loadSourceSettings(); void refreshStatus(); } }));
    void loadSourceSettings();
    void getVersion().then(v => { if (!disposed && v) setRuntimeAppVer(v); }).catch(() => undefined);
    return () => { disposed = true; cleanups.forEach(fn => fn()); };
  }, []);

  const latestVersion = latest?.version ?? '', currentVersion = coreStatus?.currentVersion ?? '';
  const coreInstalled = Boolean(coreStatus?.installed), coreStarting = Boolean(coreStatus?.starting);
  const busy = checkingLatest || installing || coreStarting, coreRunning = installing || Boolean(progress?.running);
  const effectiveAppVer = appUpdate?.currentVersion?.trim() || runtimeAppVer.trim() || null;
  const currentAppVersion = effectiveAppVer ? displayAppVersion(effectiveAppVer) : t('common.detecting');
  const latestAppVersion = appUpdate?.latestVersion ? displayAppVersion(appUpdate.latestVersion) : '';
  const appHasUpdate = Boolean(appUpdate?.updateAvailable);
  const showInstallNow = !external && Boolean(appUpdate?.updateAvailable && appUpdate.autoUpdateSupported);
  const appReleaseLabel = t('appUpdate.openRelease');
  const rawUnsupported = appUpdate?.unsupportedReason?.trim() || '';
  const directoryIssue = isWebUiMode && !external && appUpdate && !appUpdate.autoUpdateSupported ? appUpdate.directoryIssue : undefined;
  const appUnsupportedReason = directoryIssue
    ? t(directoryIssue.kind === 'readOnly' ? 'appUpdate.directory.readOnly' : 'appUpdate.directory.permissionDenied', { path: directoryIssue.path })
    : rawUnsupported ? (UNSUPPORTED_KEYS[rawUnsupported] ? t(UNSUPPORTED_KEYS[rawUnsupported]) : rawUnsupported) : null;
  const appUnavailableHint = external ? t('remote.autoUpdateHost')
    : directoryIssue ? t('appUpdate.directory.autoHint')
    : appUpdate && !appUpdate.autoUpdateSupported ? (appUnsupportedReason ?? t('appUpdate.manualFallback')) : undefined;
  const appStatusLabel = appUpdateTask.running ? t(`appUpdate.phase.${appUpdateTask.phase}` as MessageKey) : checkingApp ? t('appUpdate.phase.checking') : appUpdateError ? t(appUpdateTask.phase === 'failed' || appUpdate ? 'appUpdate.phase.failed' : 'kernel.update.failed') : appHasUpdate ? t('appUpdate.available', { version: latestAppVersion }) : appUpdate ? t('appUpdate.upToDate') : null;
  const appStatusTone = appUpdateTask.running || checkingApp ? 'info' : appUpdateError ? 'error' : !appUpdate ? 'info' : appHasUpdate ? 'update' : 'success';
  const coreStatusTone = coreRunning || checkingLatest ? 'info' : latestError ? 'error' : coreHasUpdate ? 'update' : coreInstalled && latestVersion ? 'success' : 'neutral';
  const coreStatusLabel = coreRunning ? (cancellingInstall ? t('kernel.install.cancelling') : progress?.phase ? localizePhase(progress.phase, t) : t('kernel.install.inProgress'))
    : checkingLatest ? t('kernel.update.checking') : latestError ? t('kernel.update.failed') : coreHasUpdate ? t('kernel.update.available') : !coreInstalled ? t('kernel.status.notInstalled') : latestVersion ? t('appUpdate.upToDate') : null;
  const showCoreUpdate = Boolean(!external && latestVersion && (!coreInstalled || coreHasUpdate));

  const computedPct = progress?.percent ?? (progress?.total && progress.total > 0 ? (progress.downloaded / progress.total) * 100 : null);
  const progressKnown = computedPct !== null, progressPercent = Math.min(100, Math.max(0, computedPct ?? 0));
  const progressText = !progress ? '' : progress.phase === 'Installation complete' ? t('kernel.progress.completed') : progress.phase === 'Extracting' ? t('kernel.progress.extracting')
    : progress.total ? `${formatBytes(progress.downloaded)} / ${formatBytes(progress.total)}` : progress.downloaded > 0 ? formatBytes(progress.downloaded) : t('kernel.progress.waiting');
  const installTone: MessageType = progress?.result ? 'success' : progress?.phase === 'Installation failed' ? 'error' : 'info';
  const installTitle = t(coreRunning ? (cancellingInstall ? 'kernel.install.titleCancelling' : 'kernel.install.titleInstalling') : progress?.result ? 'kernel.install.titleCompleted' : progress?.phase === 'Canceled' ? 'kernel.install.titleCancelled' : 'kernel.install.titleFailed');
  const installMessage = cancellingInstall ? t('kernel.install.waitingStop') : progress?.message || (installing ? t('kernel.install.taskRunning') : '');
  const installAction = t(coreRunning ? (cancellingInstall ? 'kernel.install.cancellingShort' : progress?.cancellable ? 'kernel.install.cancel' : 'common.processing') : 'common.close');

  const sourceOptions: SelectMenuOption[] = [
    { value: 'github', label: t('kernel.versions.source.github') },
    { value: 'gitcode', label: t('kernel.versions.source.gitcode'), ...(versionSource?.gitcodeAvailable === false ? { disabled: true } : {}) },
    { value: 'gh-proxy', label: t('kernel.versions.source.ghProxy') },
    { value: 'gh-fast', label: t('kernel.versions.source.ghFast') },
    ...(versionSource?.customMirrors.map(u => ({ value: `custom:${u}`, label: downloadSourceLabel(`custom:${u}`, t) })) ?? []),
  ];
  const normalizeVer = (v: string) => v.trim().replace(/^v/i, '').toLowerCase();
  const normalizedCurrentCore = normalizeVer(currentVersion);
  const closeMirrorDialog = () => { setMirrorDialogOpen(false); setMirrorDraft(''); setSourceError(''); };
  const closeConfirm = () => setConfirmState({ open: false, version: '', mode: 'latest' });
  const openVersionDialog = () => {
    setVersionDialogOpen(true);
    if (!coreVersions.length && !coreVersionsLoading) void loadCoreVersions();
  };

  return (
    <section className="page management-page version-management-page">
      <MessageNotice message={sourceError} onDismiss={() => setSourceError('')} />
      <section className="surface-bare version-list">
        <div className="version-source-row surface-panel" aria-label={t('kernel.versions.downloadSource')}>
          <div className="version-source-copy">
            <strong>{t('kernel.versions.downloadSource')}</strong><span>{t('kernel.versions.downloadSourceHint')}</span>
            {versionSource?.gitcodeAvailable === false ? <span>{t('kernel.versions.gitcodeUnavailable')}</span> : null}
          </div>
          <div className="version-source-control">
            <SelectMenu className="version-source-select" value={versionSource?.source ?? DEFAULT_VERSION_DOWNLOAD_SOURCE}
              disabled={external || !versionSource || sourceSaving || appUpdateTask.running || installing}
              ariaLabel={t('kernel.versions.downloadSource')} onChange={v => void updateVersionSource(v as VersionDownloadSource)} options={sourceOptions} />
            <button type="button" className="primary-button version-source-add-button" disabled={external || sourceSaving || appUpdateTask.running || installing}
              onClick={() => { setSourceError(''); setMirrorDialogOpen(true); }}><span>{t('kernel.versions.customMirrorAdd')}</span></button>
          </div>
        </div>

        <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
        <div className="version-card-grid">
          <article className="version-list-item app-module-card surface-panel">
            <div className="version-item-content">
              <div className="version-card-top">
                <h2>{t(isWebUiMode ? 'kernel.versions.webCardTitle' : 'kernel.versions.appCardTitle')}</h2>
                {appStatusLabel ? <span className={`version-row-status ${appStatusTone}`} title={appUpdateError || appStatusLabel}>{appStatusLabel}</span> : null}
              </div>
              <dl className="version-metrics-comparison">
                <div className="surface-section surface-muted version-metric-tile"><dt className="version-metric-label">{t('appUpdate.current')}</dt><dd className="version-metric-value">{currentAppVersion}</dd></div>
                <div className={`surface-section surface-muted version-metric-tile ${appHasUpdate ? 'has-update' : ''}`}><dt className="version-metric-label">{t('appUpdate.latest')}</dt><dd className="version-metric-value">{latestAppVersion || t(checkingApp ? 'appUpdate.checking' : appUpdateError ? 'kernel.update.failed' : 'common.detecting')}</dd></div>
              </dl>
              {directoryIssue ? (
                <Notice tone="warn" className="app-update-permission" title={appUnsupportedReason}>
                  <span>{t(directoryIssue.platform === 'linux' ? 'appUpdate.directory.linuxHint' : 'appUpdate.directory.hint')}</span>
                  {directoryIssue.platform === 'linux' ? (
                    <a href={UPDATE_PERMISSIONS_GUIDE} target="_blank" rel="noopener noreferrer">
                      {t('appUpdate.directory.guide')} <ExternalLink size={13} aria-hidden="true" />
                    </a>
                  ) : null}
                </Notice>
              ) : null}
              {appUpdateError ? (
                <div className="app-version-info-section">
                  <MessageNotice message={appUpdateError} />
                </div>
              ) : null}
            </div>
            <div className={`version-card-actions app-actions actions-count-${showInstallNow ? 3 : 2}${showInstallNow ? ' has-install-now' : ''}`}>
              <button type="button" className="secondary-button" disabled={checkingApp || appUpdateTask.running} onClick={() => void checkAppUpdate()}><RefreshCw size={15} className={checkingApp ? 'spin' : ''} aria-hidden="true" /><span>{t(checkingApp ? 'appUpdate.checking' : 'appUpdate.check')}</span></button>
              {showInstallNow ? <button type="button" className="primary-button" disabled={appUpdateTask.running || checkingApp} onClick={() => { if (appUpdate) requestAppUpdate(appUpdate); }}><Download size={15} aria-hidden="true" /><span>{t('appUpdate.installNow')}</span></button> : null}
              <button type="button" className={!appUpdate?.autoUpdateSupported && appHasUpdate ? 'primary-button' : 'secondary-button'} title={appReleaseLabel}
                onClick={() => void openAppRelease(appUpdate?.releaseUrl || APP_RELEASE_URL)}>
                <ExternalLink size={15} aria-hidden="true" /><span>{appReleaseLabel}</span>
              </button>
            </div>
          </article>

          <article className="version-list-item core-module-card surface-panel">
            <div className="version-item-content">
              <div className="version-card-top">
                <h2>{t('kernel.versions.coreCardTitle')}</h2>
                {!external && coreStatusLabel ? <span className={`version-row-status ${coreStatusTone}`} title={coreStatusLabel}>{coreStatusLabel}</span> : null}
              </div>
              <dl className="version-metrics-comparison">
                <div className="surface-section surface-muted version-metric-tile">
                  <dt className="version-metric-label">{t('kernel.versions.current')}</dt>
                  <dd className="version-metric-value" title={currentVersion || t(external ? 'common.unavailable' : 'kernel.status.notInstalled')}>{currentVersion || t(external ? 'common.unavailable' : 'kernel.status.notInstalled')}</dd>
                </div>
                <div className={`surface-section surface-muted version-metric-tile ${coreHasUpdate ? 'has-update' : ''}`}>
                  <dt className="version-metric-label">{t('kernel.versions.latest')}</dt>
                  <dd className="version-metric-value" title={latestVersion || latestError || t('kernel.update.notChecked')}>{checkingLatest ? t('kernel.update.checking') : (latestVersion || t(latestError ? 'common.detectionFailed' : 'kernel.update.notChecked'))}</dd>
                </div>
              </dl>
              {!external && coreInstalled && !coreStatus?.running && !busy ? (
                <Notice tone="info" variant="box" className="version-core-ready-banner" action={
                  <button type="button" className="primary-button compact-button" disabled={startingCore || coreStarting} onClick={async () => {
                    if (startingCore) return;
                    setStartingCore(true);
                    try { publishStatus(await startCoreProcess()); window.dispatchEvent(new CustomEvent('app:navigate', { detail: 'home' })); }
                    catch (err) { await refreshStatus(); publishGlobalNotice({ key: 'kernel.notice.actionFailed', variables: { action: t('kernel.action.start'), error: String(err) } }, 'error'); }
                    finally { setStartingCore(false); }
                  }}><Play size={14} aria-hidden="true" /><span>{t(startingCore ? 'common.processing' : 'ui.ux.versionStartAndGoHome')}</span></button>
                }><span>{t('ui.ux.versionCoreInstalledReadyHint')}</span></Notice>
              ) : null}
              {external && <p>{t('remote.versionHost')}</p>}
              {latestError ? (
                <div className="app-version-info-section">
                  <MessageNotice message={latestError} />
                </div>
              ) : null}
            </div>
            <div className={`version-card-actions core-actions actions-count-${showCoreUpdate ? 3 : 2}`}>
              <button type="button" className="secondary-button" disabled={external || busy} onClick={() => { void checkLatest(true); void loadCoreVersions(); }}><RefreshCw size={15} className={checkingLatest ? 'spin' : ''} aria-hidden="true" /><span>{t(checkingLatest ? 'kernel.update.checking' : 'kernel.versions.check')}</span></button>
              {showCoreUpdate ? (
                <button type="button" className="primary-button" disabled={external || !latestVersion || busy}
                  title={latestVersion ? t('kernel.versions.stopAndUpdateVersion', { version: latestVersion }) : t('kernel.versions.installLatest')}
                  onClick={() => setConfirmState({ open: true, version: latestVersion, mode: 'latest' })}><Download size={15} aria-hidden="true" /><span>{t(!coreInstalled ? 'kernel.versions.installLatestMissing' : 'kernel.versions.installLatest')}</span></button>
              ) : null}
              <button type="button" className="secondary-button" disabled={external || busy} onClick={openVersionDialog}>
                <Layers size={15} aria-hidden="true" /><span>{t('kernel.versions.chooseVersion')}</span>
              </button>
            </div>
          </article>
        </div>
        <AutoUpdatePanel hostOnly={external} appUnavailableHint={appUnavailableHint} />
        <AppReleaseNotes key={appUpdate?.latestVersion ?? 'pending'} info={appUpdate} checking={checkingApp} failed={Boolean(appUpdateError)} onOpenUrl={openAppRelease} />
      </section>

      {mirrorDialogOpen ? (
        <Dialog as="form" className="install-dialog app-update-dialog custom-mirror-dialog" backdropClassName="install-dialog-backdrop custom-mirror-dialog-backdrop"
          labelledBy="custom-mirror-dialog-title" initialFocusRef={mirrorInputRef} onClose={closeMirrorDialog} closeDisabled={sourceSaving}
          onSubmit={e => { e.preventDefault(); const url = mirrorDraft.trim(); if (url) void runMirrorOp(() => addCustomDownloadMirror({ url }), 'kernel.versions.customMirrorAdded', 'kernel.versions.customMirrorAddFailed', () => { setMirrorDraft(''); setMirrorDialogOpen(false); resetAppUpdate(); resetLatest(); }); }}>
          <div className="install-dialog-heading">
            <div><span>{t('kernel.versions.downloadSource')}</span><h2 id="custom-mirror-dialog-title">{t('kernel.versions.customMirrorDialogTitle')}</h2></div>
            <button type="button" className="icon-button quiet" onClick={closeMirrorDialog} disabled={sourceSaving} title={t('common.close')} aria-label={t('common.close')}><X size={18} aria-hidden="true" /></button>
          </div>
          <p className="custom-mirror-dialog-description">{t('kernel.versions.customMirrorDialogDescription')}</p>
          <input ref={mirrorInputRef} type="url" value={mirrorDraft} disabled={sourceSaving} placeholder={t('kernel.versions.customMirrorPlaceholder')} aria-label={t('kernel.versions.customMirrorPlaceholder')} onChange={e => setMirrorDraft(e.currentTarget.value)} />
          {versionSource?.customMirrors.length ? (
            <div className="custom-mirror-dialog-list">
              <span>{t('kernel.versions.customMirrorSaved')}</span>
              {versionSource.customMirrors.map(url => (
                <div key={url}><span title={url}>{url}</span>
                  <button type="button" className="icon-button danger ghost small-button" disabled={sourceSaving} title={t('kernel.versions.customMirrorRemove')} aria-label={t('kernel.versions.customMirrorRemove')}
                    onClick={() => void runMirrorOp(() => removeCustomDownloadMirror({ url }), 'kernel.versions.customMirrorRemoved', 'kernel.versions.customMirrorRemoveFailed', () => { if (versionSource?.source === `custom:${url}`) { resetAppUpdate(); resetLatest(); } })}><Trash2 size={15} aria-hidden="true" /></button>
                </div>
              ))}
            </div>
          ) : null}
          <div className="app-update-dialog-actions">
            <button type="button" className="secondary-button" disabled={sourceSaving} onClick={closeMirrorDialog}>{t('common.cancel')}</button>
            <button type="submit" className="secondary-button" disabled={!mirrorDraft.trim() || sourceSaving}><span>{t('kernel.versions.customMirrorConfirm')}</span></button>
          </div>
        </Dialog>
      ) : null}

      {versionDialogOpen ? (
        <Dialog className="install-dialog app-update-dialog core-version-dialog" backdropClassName="install-dialog-backdrop"
          labelledBy="core-version-dialog-title" onClose={() => setVersionDialogOpen(false)} dismissOnBackdrop>
          <div className="install-dialog-heading core-version-dialog-heading">
            <div className="core-version-dialog-title-group">
              <span className="core-version-dialog-eyebrow">{t('kernel.versions.coreCardTitle')}</span>
              <h2 id="core-version-dialog-title">{t('kernel.versions.chooseVersion')}</h2>
            </div>
            <div className="core-version-dialog-tools">
              <button type="button" className="icon-button quiet small-button" disabled={coreVersionsLoading || busy} onClick={() => void loadCoreVersions()}
                title={t('common.refresh')} aria-label={t('common.refresh')}><RefreshCw size={15} className={coreVersionsLoading ? 'spin' : ''} aria-hidden="true" /></button>
              <button type="button" className="icon-button quiet small-button" onClick={() => setVersionDialogOpen(false)}
                title={t('common.close')} aria-label={t('common.close')}><X size={16} aria-hidden="true" /></button>
            </div>
          </div>
          {coreVersionsError ? <MessageNotice message={coreVersionsError} onDismiss={() => setCoreVersionsError('')} /> : null}
          <div className="core-version-dialog-list" role="listbox" aria-label={t('kernel.versions.chooseVersion')}>
            {coreVersionsLoading && !coreVersions.length ? (
              <div className="core-version-dialog-empty"><LoaderCircle size={16} className="spin" aria-hidden="true" /><span>{t('kernel.versions.loadingVersions')}</span></div>
            ) : !coreVersions.length ? (
              <div className="core-version-dialog-empty"><span>{t('kernel.versions.noVersions')}</span></div>
            ) : coreVersions.map((item) => {
              const selected = item.version === selectedCoreVer;
              const normalizedItem = normalizeVer(item.version);
              const isCurrent = Boolean(normalizedCurrentCore && normalizedItem === normalizedCurrentCore);
              const isLatest = Boolean(latestVersion && normalizedItem === normalizeVer(latestVersion));
              return (
                <button type="button" role="option" aria-selected={selected} key={item.version}
                  className={`core-version-option${selected ? ' selected' : ''}`}
                  onClick={() => setSelectedCoreVer(item.version)}
                  onDoubleClick={() => { if (!busy) { setVersionDialogOpen(false); setConfirmState({ open: true, version: item.version, mode: 'selected' }); } }}>
                  <span className="core-version-option-main">
                    <strong>{item.version}</strong>
                    {isLatest ? <span className="core-version-tag latest">{t('kernel.versions.latest')}</span> : null}
                    {isCurrent ? <span className="core-version-tag current">{t('kernel.versions.current')}</span> : null}
                    {item.prerelease ? <span className="core-version-tag prerelease">{t('kernel.versions.prerelease')}</span> : null}
                  </span>
                  <span className={`core-version-check${selected ? ' is-selected' : ''}`} aria-hidden="true">
                    {selected ? <Check size={14} /> : null}
                  </span>
                </button>
              );
            })}
          </div>
          {bundledCore ? (
            <div className="core-version-bundled-row surface-section surface-muted">
              <div className="core-version-bundled-copy">
                <div className="core-version-bundled-heading">
                  <strong>{t('kernel.versions.installBundled')}</strong>
                  <span className="core-version-tag">{bundledCore.version}</span>
                </div>
                <span>{t('kernel.versions.installBundledTitle', { version: bundledCore.version })}</span>
              </div>
              <button type="button" className="secondary-button compact-button" disabled={installing || coreStarting}
                onClick={() => { setVersionDialogOpen(false); void installCore({ kind: 'bundled' }); }}>
                <Package size={14} aria-hidden="true" /><span>{t('ecpaPlugins.install')}</span>
              </button>
            </div>
          ) : null}
          <div className="app-update-dialog-actions">
            <button type="button" className="secondary-button" onClick={() => setVersionDialogOpen(false)}>{t('common.cancel')}</button>
            <button type="button" className="primary-button" disabled={!selectedCoreVer || busy}
              onClick={() => { setVersionDialogOpen(false); setConfirmState({ open: true, version: selectedCoreVer, mode: 'selected' }); }}>
              <Download size={15} aria-hidden="true" /><span>{t('kernel.versions.installSelected')}</span>
            </button>
          </div>
        </Dialog>
      ) : null}

      {confirmState.open || confirmState.version ? (
        <Dialog className="install-dialog app-update-dialog" backdropClassName="install-dialog-backdrop app-update-dialog-backdrop" labelledBy="core-update-confirm-title" onClose={closeConfirm}>
          <div className="install-dialog-heading"><span className="install-dialog-eyebrow">{t('kernel.dialog.install')}</span><h2 id="core-update-confirm-title">{t('kernel.versions.confirmUpdateTitle')}</h2></div>
          <p className="app-update-confirm-copy">{t('kernel.versions.stopAndConfirmDescription', { version: confirmState.version })}</p>
          <div className="app-update-dialog-actions">
            <button type="button" className="secondary-button" onClick={closeConfirm}>{t('common.cancel')}</button>
            <button type="button" className="primary-button" onClick={() => { const version = confirmState.version; closeConfirm(); void installCore({ kind: 'release', version }); }}><Download size={15} aria-hidden="true" /><span>{t(confirmState.mode === 'selected' ? 'kernel.versions.installSelected' : 'kernel.versions.installLatest')}</span></button>
          </div>
        </Dialog>
      ) : null}

      {installDialogOpen && progress ? (
        <Dialog as="div" className={`install-dialog ${installTone}`} backdropClassName="install-dialog-backdrop" labelledBy="install-dialog-title" describedBy="install-dialog-message"
          busy={coreRunning} tabIndex={-1} onClose={() => { if (!coreRunning) resetProgressUi(); }} closeDisabled={coreRunning}>
          <div className="install-dialog-heading"><span className="install-dialog-eyebrow">{t('kernel.dialog.install')}</span><h2 id="install-dialog-title">{installTitle}</h2></div>
          <div className="install-dialog-phase"><span>{t('kernel.dialog.phase')}</span><strong className="phase-badge">{cancellingInstall ? t('kernel.install.cancellingShort') : localizePhase(progress.phase, t)}</strong></div>
          <div className={`install-progress-track ${progressKnown ? '' : coreRunning ? 'unknown is-running' : 'unknown'}`}><span className="install-progress-fill" style={progressKnown ? { width: `${progressPercent}%` } : undefined} /></div>
          <div className="install-progress-meta"><strong>{progressKnown ? `${progressPercent.toFixed(1)}%` : t('kernel.dialog.unknownProgress')}</strong><span>{progressText}</span></div>
          <div id="install-dialog-message" className={`install-dialog-message ${installTone}`} aria-live="polite">{installMessage || '\u00a0'}</div>
          <div className="install-dialog-actions">
            <button type="button" className={coreRunning ? 'danger-button' : 'primary-button'} disabled={coreRunning && (cancellingInstall || !progress?.cancellable)}
              onClick={coreRunning ? cancelInstall : () => { if (!coreRunning) resetProgressUi(); }}>{installAction}</button>
          </div>
        </Dialog>
      ) : null}
    </section>
  );
}
