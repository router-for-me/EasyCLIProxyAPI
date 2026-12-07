import { useCallback, useEffect, useRef, useState } from 'react';
import { Download, Package, Play, RefreshCw, Trash2, X } from 'lucide-react';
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
import { checkAppVersionDisplay, getAppVersionBaselines, type AppUpdateInfo, type AppVersionBaselines, type AppVersionSeries } from '../services/appUpdates';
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
export const APP_PREVIEW_RELEASES_URL = 'https://github.com/router-for-me/EasyCLIProxyAPI/releases?q=preview-&expanded=true';
export const APP_RELEASE_TAG_BASE_URL = 'https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag';
export const DEFAULT_VERSION_DOWNLOAD_SOURCE = 'github';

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
type Translate = ReturnType<typeof useI18n>['t'];

const downloadSourceLabel = (src: VersionDownloadSource, t: Translate) => {
  if (!src.startsWith('custom:')) return t(SOURCE_KEYS[src] ?? 'kernel.versions.source.github');
  try { return `${t('kernel.versions.source.custom')} · ${new URL(src.slice(7)).host}`; }
  catch { return t('kernel.versions.source.custom'); }
};
export const getAppReleaseUrl = (ch = 'stable') => {
  const n = ch.trim();
  return n === 'preview' ? APP_PREVIEW_RELEASES_URL : n.startsWith('preview-') ? `${APP_RELEASE_TAG_BASE_URL}/${n}` : APP_RELEASE_URL;
};
export const resolveAppDownloadUrl = (info: Pick<AppUpdateInfo, 'downloadUrl' | 'releaseUrl' | 'updateChannel'> | null | undefined, ch = 'stable') =>
  info?.downloadUrl?.trim() || info?.releaseUrl?.trim() || getAppReleaseUrl(ch || info?.updateChannel || 'stable');
export const displayAppVersion = (v: string) => (v.trim().startsWith('v') ? v.trim() : `v${v.trim()}`);
export function selectAppVersionComparison(ch: string, baselines: AppVersionBaselines | null, info: AppUpdateInfo | null) {
  const preview = ch === 'preview' || ch.startsWith('preview-');
  const comparison = info?.updateChannel === ch ? info : null;
  return {
    preview, installed: (comparison?.installedSeries ?? baselines?.installedSeries) === (preview ? 'preview' : 'stable'),
    current: comparison ? comparison.currentVersion : baselines?.[preview ? 'preview' : 'stable'] ?? null, comparison,
  };
}
const localizePhase = (p: string, t: Translate) => {
  if (PHASE_KEYS[p]) return t(PHASE_KEYS[p]);
  if (p === 'Preparing to install the latest version') return t('kernel.install.installingLatest');
  const v = p.match(/^Preparing to install (.+)$/)?.[1];
  return v ? t('kernel.install.installingVersion', { version: v }) : p;
};
const formatBytes = (b: number) => b < 1024 ? `${b} B` : b < 1048576 ? `${(b / 1024).toFixed(1)} KB` : `${(b / 1048576).toFixed(1)} MB`;

export function VersionManagementPage({ displaySeries = 'stable' }: { displaySeries?: AppVersionSeries }) {
  const external = Boolean(selectedRemoteEndpoint());
  const capabilities = useRuntimeCapabilities();
  const isWebUiMode = capabilities.mode === 'webui';
  const { t } = useI18n();
  const { task: appUpdateTask, requestInstall: requestAppUpdate } = useAppUpdate();
  const { status: coreStatus, refreshStatus, publishStatus } = useCoreRuntime();
  const { latest, error: latestError, checking: checkingLatest, hasUpdate: coreHasUpdate, check: checkLatest, reset: resetLatest } = useCoreUpdate();
  const feedback = useAppNotice();
  const { showNotice } = feedback;

  const [startingCore, setStartingCore] = useState(false);
  const [appBaselines, setAppBaselines] = useState<AppVersionBaselines | null>(null);
  const [runtimeAppVer, setRuntimeAppVer] = useState(() => capabilities.appVersion || '');
  const [appCheck, setAppCheck] = useState<{ series: AppVersionSeries; info: AppUpdateInfo | null; error: string } | null>(null);
  const [bundledCore, setBundledCore] = useState<BundledCoreInfo | null>(null);
  const [bundledCoreError, setBundledCoreError] = useState('');
  const [coreVersions, setCoreVersions] = useState<CoreVersionOption[]>([]);
  const [coreVersionsLoading, setCoreVersionsLoading] = useState(false);
  const [coreVersionsError, setCoreVersionsError] = useState('');
  const [selectedCoreVer, setSelectedCoreVer] = useState('');
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<CoreInstallTask | null>(null);
  const [installDialogOpen, setInstallDialogOpen] = useState(false);
  const [confirmState, setConfirmState] = useState<{ open: boolean; version: string }>({ open: false, version: '' });
  const [cancellingInstall, setCancellingInstall] = useState(false);
  const [versionSource, setVersionSource] = useState<VersionSourceSettings | null>(null);
  const [sourceSaving, setSourceSaving] = useState(false);
  const [sourceError, setSourceError] = useState('');
  const [mirrorDraft, setMirrorDraft] = useState('');
  const [mirrorDialogOpen, setMirrorDialogOpen] = useState(false);

  const reqSeq = useRef(0), mirrorInputRef = useRef<HTMLInputElement>(null), doneKeyRef = useRef(''), manualInstallRef = useRef(false), visitRef = useRef({});

  const checkAppUpdate = useCallback(async () => {
    const seq = ++reqSeq.current;
    setAppCheck(null);
    try { const info = await checkAppVersionDisplay(displaySeries); if (seq === reqSeq.current) setAppCheck({ series: displaySeries, info, error: '' }); }
    catch (err) { if (seq === reqSeq.current) setAppCheck({ series: displaySeries, info: null, error: String(err) }); }
  }, [displaySeries]);

  const activeCheck = appCheck?.series === displaySeries ? appCheck : null;
  const checkingApp = activeCheck === null;
  const appUpdateError = activeCheck?.error || '';
  const { preview: appIsPreview, current: resolvedAppVer, comparison: appUpdate } = selectAppVersionComparison(displaySeries, appBaselines, activeCheck?.info ?? null);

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
      setVersionSource(settings); resetLatest(); void loadCoreVersions();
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
    try { await openExternalUrl({ url: url || appUpdate?.releaseUrl || getAppReleaseUrl(displaySeries) }); }
    catch (err) { showNotice({ key: 'kernel.error.openUpdate', variables: { error: String(err) } }, 'error'); }
  };

  useEffect(() => { void checkAppUpdate(); return () => { reqSeq.current += 1; }; }, [checkAppUpdate]);
  useEffect(() => { if (!external && recordVisit(visitRef.current) && !checkingLatest) void checkLatest(); }, [checkLatest, checkingLatest]);
  useEffect(() => {
    let disposed = false;
    const cleanups: (() => void)[] = [];
    const sub = (p: Promise<() => void>) => void p.then(stop => { if (disposed) stop(); else cleanups.push(stop); }).catch(() => undefined);
    if (!external) {
      sub(onCoreInstallProgress(e => { applyInstallTask(e.payload, manualInstallRef.current, manualInstallRef.current); if (!e.payload.running) manualInstallRef.current = false; }));
      void getCoreInstallTask().then(task => applyInstallTask(task, false, false)).catch(() => undefined);
      void loadCoreVersions();
      void detectBundledCore().then(info => { if (!disposed) setBundledCore(info); }).catch(err => { if (!disposed) setBundledCoreError(String(err)); });
    }
    sub(onConfigFilesChanged(() => { if (!disposed) { void loadSourceSettings(); void refreshStatus(); } }));
    void loadSourceSettings();
    void getAppVersionBaselines().then(v => { if (!disposed) setAppBaselines(v); }).catch(() => undefined);
    void getVersion().then(v => { if (!disposed && v) setRuntimeAppVer(v); }).catch(() => undefined);
    return () => { disposed = true; cleanups.forEach(fn => fn()); };
  }, []);

  const latestVersion = latest?.version ?? '', currentVersion = coreStatus?.currentVersion ?? '';
  const coreInstalled = Boolean(coreStatus?.installed), coreStarting = Boolean(coreStatus?.starting);
  const busy = checkingLatest || installing || coreStarting, coreRunning = installing || Boolean(progress?.running);
  const installedSeries = appUpdate?.installedSeries ?? appBaselines?.installedSeries ?? null;
  const fallbackStable = !appIsPreview && !external && installedSeries !== 'preview' && runtimeAppVer.trim() && !runtimeAppVer.includes('-preview') ? runtimeAppVer.trim() : null;
  const effectiveAppVer = resolvedAppVer ?? fallbackStable;
  const currentAppVersion = effectiveAppVer ? (appIsPreview ? effectiveAppVer : displayAppVersion(effectiveAppVer)) : t(appBaselines || appUpdate ? 'appUpdate.baselineUnknown' : 'common.detecting');
  const latestPkgVer = appUpdate?.latestVersion ? displayAppVersion(appUpdate.latestVersion) : '';
  const latestAppVersion = appUpdate?.latestSeriesVersion ? (appIsPreview ? appUpdate.latestSeriesVersion : displayAppVersion(appUpdate.latestSeriesVersion)) : '';
  const appHasUpdate = Boolean(appUpdate?.updateAvailable);
  const showInstallNow = !external && Boolean(appUpdate?.installAvailable && appUpdate.autoUpdateSupported);
  const appDownloadLabel = isWebUiMode ? t('appUpdate.openRelease') : t(appIsPreview ? 'appUpdate.downloadPreview' : 'appUpdate.downloadStable');
  const appDownloadTitle = isWebUiMode ? t('appUpdate.openRelease') : latestPkgVer ? [t('appUpdate.downloadTitle', { version: latestPkgVer }), appUpdate?.downloadFileName].filter(Boolean).join(' · ') : appDownloadLabel;
  const rawUnsupported = appUpdate?.unsupportedReason?.trim() || '';
  const appUnsupportedReason = rawUnsupported ? (UNSUPPORTED_KEYS[rawUnsupported] ? t(UNSUPPORTED_KEYS[rawUnsupported]) : rawUnsupported) : null;
  const appStatusLabel = appUpdateTask.running ? t(`appUpdate.phase.${appUpdateTask.phase}` as MessageKey) : appUpdateError ? t('kernel.update.failed') : appHasUpdate ? t('appUpdate.available', { version: latestAppVersion }) : checkingApp ? t('appUpdate.phase.checking') : null;
  const appStatusTone = appUpdateError ? 'error' : appUpdateTask.running || checkingApp || !appUpdate ? 'info' : appHasUpdate ? 'update' : 'neutral';
  const coreStatusTone = coreRunning ? 'info' : latestError ? 'error' : coreHasUpdate ? 'update' : 'neutral';
  const coreStatusLabel = coreRunning ? (cancellingInstall ? t('kernel.install.cancelling') : progress?.phase ? localizePhase(progress.phase, t) : t('kernel.install.inProgress'))
    : latestError ? t('kernel.update.failed') : coreHasUpdate ? t('kernel.update.available') : !coreInstalled ? t('kernel.status.notInstalled') : null;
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
  const coreVerOptions: SelectMenuOption[] = !coreVersions.length
    ? [{ value: '', label: t(coreVersionsLoading ? 'kernel.versions.loadingVersions' : 'kernel.versions.noVersions'), disabled: true }]
    : coreVersions.map(v => ({ value: v.version, label: `${v.version}${v.prerelease ? ` · ${t('kernel.versions.prerelease')}` : ''}` }));
  const closeMirrorDialog = () => { setMirrorDialogOpen(false); setMirrorDraft(''); setSourceError(''); };
  const closeConfirm = () => setConfirmState({ open: false, version: '' });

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
              <div className="app-version-info-section">
                <MessageNotice message={appUpdateError} />
                <AutoUpdatePanel hostOnly={external} embedded appUnavailableHint={external ? t('remote.autoUpdateHost') : appUpdate && !appUpdate.autoUpdateSupported ? (appUnsupportedReason ?? t('appUpdate.manualFallback')) : undefined} />
              </div>
            </div>
            <div className={`version-card-actions app-actions actions-count-${showInstallNow ? 3 : 2}${showInstallNow ? ' has-install-now' : ''}`}>
              <button type="button" className="secondary-button" disabled={checkingApp || appUpdateTask.running} onClick={() => void checkAppUpdate()}><RefreshCw size={15} className={checkingApp ? 'spin' : ''} aria-hidden="true" /><span>{t(checkingApp ? 'appUpdate.checking' : 'appUpdate.check')}</span></button>
              {showInstallNow ? <button type="button" className="primary-button" disabled={appUpdateTask.running || checkingApp} onClick={() => { if (appUpdate) requestAppUpdate(appUpdate); }}><Download size={15} aria-hidden="true" /><span>{t('appUpdate.installNow')}</span></button> : null}
              <button type="button" className={!appUpdate?.autoUpdateSupported && appHasUpdate ? 'primary-button' : 'secondary-button'} title={appDownloadTitle}
                onClick={() => void openAppRelease(isWebUiMode ? (appUpdate?.releaseUrl || getAppReleaseUrl(displaySeries)) : resolveAppDownloadUrl(appUpdate, displaySeries))}>
                <Download size={15} aria-hidden="true" /><span>{appDownloadLabel}</span>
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
              <div className="core-version-picker">
                {latestError ? <MessageNotice message={latestError} /> : null}
                <div className="core-version-picker-label"><span>{t('kernel.versions.chooseVersion')}</span></div>
                <div className="core-version-picker-row">
                  <div className="core-version-select-wrap">
                    <SelectMenu className="core-version-select" value={selectedCoreVer} disabled={coreVersionsLoading || busy || !coreVersions.length}
                      ariaLabel={t('kernel.versions.chooseVersion')} onChange={setSelectedCoreVer} options={coreVerOptions} maxDropdownHeight={280} />
                  </div>
                  <button type="button" className="secondary-button core-version-install-btn" disabled={!selectedCoreVer || busy}
                    onClick={() => setConfirmState({ open: false, version: selectedCoreVer })}><Download size={15} aria-hidden="true" /><span>{t('kernel.versions.installSelected')}</span></button>
                </div>
                {coreVersionsError ? <MessageNotice message={coreVersionsError} /> : null}
              </div>
            </div>
            <div className={`version-card-actions core-actions actions-count-${showCoreUpdate ? 3 : 2}`}>
              <button type="button" className="secondary-button" disabled={external || busy} onClick={() => { void checkLatest(true); void loadCoreVersions(); }}><RefreshCw size={15} className={checkingLatest ? 'spin' : ''} aria-hidden="true" /><span>{t(checkingLatest ? 'kernel.update.checking' : 'kernel.versions.check')}</span></button>
              {showCoreUpdate ? (
                <button type="button" className="primary-button" disabled={external || !latestVersion || busy}
                  title={latestVersion ? t('kernel.versions.stopAndUpdateVersion', { version: latestVersion }) : t('kernel.versions.installLatest')}
                  onClick={() => setConfirmState({ open: true, version: latestVersion })}><Download size={15} aria-hidden="true" /><span>{t(!coreInstalled ? 'kernel.versions.installLatestMissing' : 'kernel.versions.installLatest')}</span></button>
              ) : null}
              <button type="button" className="secondary-button" disabled={!bundledCore || installing || coreStarting}
                title={bundledCoreError || (bundledCore ? t('kernel.versions.installBundledTitle', { version: bundledCore.version }) : t('kernel.versions.noBundled'))}
                onClick={() => void installCore({ kind: 'bundled' })}><Package size={15} aria-hidden="true" /><span>{t('kernel.versions.installBundled')}</span></button>
            </div>
          </article>
        </div>
        <AppReleaseNotes key={appUpdate?.latestVersion ?? 'pending'} info={appUpdate} checking={checkingApp} failed={Boolean(appUpdateError)} onOpenUrl={openAppRelease} />
      </section>

      {mirrorDialogOpen ? (
        <Dialog as="form" className="install-dialog app-update-dialog custom-mirror-dialog" backdropClassName="install-dialog-backdrop custom-mirror-dialog-backdrop"
          labelledBy="custom-mirror-dialog-title" initialFocusRef={mirrorInputRef} onClose={closeMirrorDialog} closeDisabled={sourceSaving}
          onSubmit={e => { e.preventDefault(); const url = mirrorDraft.trim(); if (url) void runMirrorOp(() => addCustomDownloadMirror({ url }), 'kernel.versions.customMirrorAdded', 'kernel.versions.customMirrorAddFailed', () => { setMirrorDraft(''); setMirrorDialogOpen(false); resetLatest(); }); }}>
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
                    onClick={() => void runMirrorOp(() => removeCustomDownloadMirror({ url }), 'kernel.versions.customMirrorRemoved', 'kernel.versions.customMirrorRemoveFailed', () => { if (versionSource?.source === `custom:${url}`) resetLatest(); })}><Trash2 size={15} aria-hidden="true" /></button>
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

      {confirmState.open || confirmState.version ? (
        <Dialog className="install-dialog app-update-dialog" backdropClassName="install-dialog-backdrop app-update-dialog-backdrop" labelledBy="core-update-confirm-title" onClose={closeConfirm}>
          <div className="install-dialog-heading"><span className="install-dialog-eyebrow">{t('kernel.dialog.install')}</span><h2 id="core-update-confirm-title">{t('kernel.versions.confirmUpdateTitle')}</h2></div>
          <p className="app-update-confirm-copy">{t('kernel.versions.stopAndConfirmDescription', { version: confirmState.version })}</p>
          <div className="app-update-dialog-actions">
            <button type="button" className="secondary-button" onClick={closeConfirm}>{t('common.cancel')}</button>
            <button type="button" className="primary-button" onClick={() => { const version = confirmState.version; closeConfirm(); void installCore({ kind: 'release', version }); }}><Download size={15} aria-hidden="true" /><span>{t('kernel.versions.installLatest')}</span></button>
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
