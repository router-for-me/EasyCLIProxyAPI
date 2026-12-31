import { onAppUpdateProgress } from './services/events';
import { checkAppUpdate, getAppUpdateTask, startAppUpdate, cancelAppUpdate } from './services/appUpdates';
import type { AppUpdateInfo, AppUpdateTask } from './services/appUpdates';
import { isWebUi } from './services/platform';
import { MessageNotice } from './appNotice';
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { Download, RefreshCw } from 'lucide-react';
import { getCurrentLocale, translate, useI18n } from './i18n';
import { Dialog } from './components/Dialog';
import { Checkbox } from './components/Checkbox';

export type { AppUpdateInfo } from './services/appUpdates';

export type { AppUpdatePhase } from './services/appUpdates';

export type { AppUpdateTask } from './services/appUpdates';

type AppUpdateContextValue = {
  info: AppUpdateInfo | null;
  task: AppUpdateTask;
  error: string;
  checking: boolean;
  installOffer: AppUpdateInfo | null;
  confirmOpen: boolean;
  hasUpdate: boolean;
  processing: boolean;
  check: () => Promise<void>;
  reset: () => void;
  requestInstall: (offer: AppUpdateInfo) => void;
  dismissConfirm: () => void;
  install: (preserveCore?: boolean) => Promise<void>;
  cancel: () => Promise<void>;
};

const idleTask: AppUpdateTask = {
  running: false,
  cancellable: false,
  phase: 'idle',
  targetVersion: null,
  downloadedBytes: 0,
  totalBytes: null,
  percent: null,
  message: null,
};

const AppUpdateContext = createContext<AppUpdateContextValue | null>(null);

export function AppUpdateProvider({ children, enabled = true }: { children: ReactNode; enabled?: boolean }) {
  const [info, setInfo] = useState<AppUpdateInfo | null>(null);
  const [reportedTask, setReportedTask] = useState<AppUpdateTask>(idleTask);
  const [startingTask, setStartingTask] = useState<AppUpdateTask | null>(null);
  const task = reportedTask.running ? reportedTask : startingTask ?? reportedTask;
  const [error, setError] = useState('');
  const [checking, setChecking] = useState(false);
  const [installOffer, setInstallOffer] = useState<AppUpdateInfo | null>(null);
  const confirmOpen = installOffer !== null;
  const startupCheckStarted = useRef(false);
  const checkSequence = useRef(0);
  const taskRevision = useRef(0);

  const reset = useCallback(() => {
    checkSequence.current += 1;
    setInfo(null);
    setError('');
    setChecking(false);
    setInstallOffer(null);
    setReportedTask((current) => (current.running ? current : idleTask));
  }, []);

  const check = useCallback(async () => {
    const sequence = ++checkSequence.current;
    setChecking(true);
    setError('');
    try {
      const result = await checkAppUpdate();
      if (sequence !== checkSequence.current) return;
      setInfo(result);
      setReportedTask((current) => (
        current.running
          ? current
          : {
              ...current,
              phase: result.updateAvailable ? 'available' : 'idle',
              targetVersion: result.updateAvailable ? result.latestVersion : null,
              message: null,
            }
      ));
    } catch (nextError) {
      if (sequence !== checkSequence.current) return;
      setInfo(null);
      setReportedTask((current) => (
        current.running
          ? current
          : {
              ...current,
              phase: 'idle',
              targetVersion: null,
              message: null,
            }
      ));
      setError(String(nextError));
    } finally {
      if (sequence === checkSequence.current) setChecking(false);
    }
  }, []);

  useEffect(() => {
    if (!enabled) {
      setInstallOffer(null);
      return;
    }
    let disposed = false;
    let stopListening: (() => void) | undefined;

    const revision = taskRevision.current;
    void getAppUpdateTask()
      .then((current) => {
        if (!disposed && revision === taskRevision.current) setReportedTask(current);
      })
      .catch(() => undefined);

    void onAppUpdateProgress((event) => {
      if (disposed) return;
      taskRevision.current += 1;
      setStartingTask(null);
      setReportedTask(event.payload);
      if (event.payload.phase === 'failed') {
        setError(event.payload.message || translate(getCurrentLocale(), 'appUpdate.phase.failed'));
      } else if (event.payload.phase !== 'cancelled') {
        setError('');
      }
    }).then((stop) => {
      if (disposed) stop();
      else stopListening = stop;
    }).catch(() => undefined);

    if (!startupCheckStarted.current) {
      startupCheckStarted.current = true;
      void check();
    }
    return () => {
      disposed = true;
      stopListening?.();
    };
  }, [enabled]);

  useEffect(() => {
    if (!isWebUi() || task.phase !== 'restarting') return;
    let disposed = false;
    let sawDisconnect = false;
    const expectedVersion = task.targetVersion?.replace(/^v/i, '') || '';
    const startedAt = Date.now();
    let timerId: number | null = null;

    const probe = async () => {
      if (disposed) return;
      try {
        const response = await fetch('/api/auth/status', {
          method: 'GET',
          cache: 'no-store',
          credentials: 'same-origin',
        });
        if (response.ok) {
          const payload = (await response.json().catch(() => null)) as { version?: string } | null;
          const liveVersion = typeof payload?.version === 'string' ? payload.version.replace(/^v/i, '') : '';
          const versionMatched = Boolean(expectedVersion && liveVersion && liveVersion === expectedVersion);
          if (versionMatched || sawDisconnect || Date.now() - startedAt > 5000) {
            window.location.reload();
            return;
          }
        } else {
          sawDisconnect = true;
        }
      } catch {
        sawDisconnect = true;
      }
      if (!disposed) {
        timerId = window.setTimeout(() => { void probe(); }, 1200);
      }
    };

    timerId = window.setTimeout(() => { void probe(); }, 1500);
    return () => {
      disposed = true;
      if (timerId !== null) window.clearTimeout(timerId);
    };
  }, [task.phase, task.targetVersion]);

  const install = useCallback(async (preserveCore = false) => {
    setInstallOffer(null);
    if (!installOffer?.updateAvailable || !installOffer.autoUpdateSupported) return;
    setError('');
    const revision = ++taskRevision.current;
    const pending: AppUpdateTask = {
      ...idleTask, running: true, phase: 'checking', preserveCore, targetVersion: installOffer.latestVersion,
    };
    setStartingTask(pending);
    try {
      const started = await startAppUpdate(preserveCore, installOffer.latestVersion);
      // Progress events and the command response travel independently in the WebUI.
      if (revision !== taskRevision.current) return;
      const snapshot = started ?? await getAppUpdateTask();
      if (revision !== taskRevision.current) return;
      setReportedTask(snapshot.phase === 'idle' || snapshot.phase === 'available'
        ? { ...pending, cancellable: true } : snapshot);
      if (snapshot.phase === 'failed') setError(snapshot.message || translate(getCurrentLocale(), 'appUpdate.phase.failed'));
    } catch (nextError) {
      if (revision === taskRevision.current) setError(String(nextError));
    } finally {
      if (revision === taskRevision.current) setStartingTask(null);
    }
  }, [installOffer]);

  const cancel = useCallback(async () => {
    setError('');
    try {
      await cancelAppUpdate();
    } catch (nextError) {
      setError(String(nextError));
    }
  }, []);

  const value = useMemo<AppUpdateContextValue>(() => ({
    info,
    task,
    error,
    checking,
    installOffer,
    confirmOpen,
    hasUpdate: enabled && Boolean(info?.updateAvailable),
    processing: task.running,
    check,
    reset,
    requestInstall: (offer) => setInstallOffer(offer),
    dismissConfirm: () => setInstallOffer(null),
    install,
    cancel,
  }), [cancel, check, checking, confirmOpen, enabled, error, info, install, installOffer, reset, task]);

  return <AppUpdateContext.Provider value={value}>{children}</AppUpdateContext.Provider>;
}

export function useAppUpdate() {
  const context = useContext(AppUpdateContext);
  if (!context) throw new Error('useAppUpdate must be used inside AppUpdateProvider');
  return context;
}

export function AppUpdateDialog() {
  const { t } = useI18n();
  const {
    installOffer: info,
    task,
    error,
    confirmOpen,
    dismissConfirm,
    install,
    cancel,
  } = useAppUpdate();
  const [restartCore, setRestartCore] = useState(true);
  useLayoutEffect(() => {
    if (confirmOpen) setRestartCore(true);
  }, [confirmOpen]);
  const preserveCore = info?.preserveCoreSupported === true && !restartCore;
  if (!confirmOpen && !task.running) return null;

  const percent = task.percent ?? (
    task.totalBytes && task.totalBytes > 0
      ? (task.downloadedBytes / task.totalBytes) * 100
      : null
  );
  const phaseLabel = t(`appUpdate.phase.${task.phase}` as Parameters<typeof t>[0]);

  return (
    <Dialog
      className="install-dialog app-update-dialog"
      backdropClassName="install-dialog-backdrop app-update-dialog-backdrop"
      labelledBy="app-update-dialog-title"
      onClose={confirmOpen ? dismissConfirm : undefined}
      closeDisabled={task.running}
    >
      <div className="install-dialog-heading">
        <span>{t('appUpdate.eyebrow')}</span>
        <h2 id="app-update-dialog-title">
          {confirmOpen ? t('appUpdate.confirmTitle') : t('appUpdate.progressTitle')}
        </h2>
      </div>

      {confirmOpen ? (
        <>
          <p className="app-update-confirm-copy">
            {t('appUpdate.confirmDescription', { version: info?.latestVersion ?? '' })}
          </p>
          <Checkbox checked={!preserveCore} onChange={event => setRestartCore(event.target.checked)}
            disabled={!info?.preserveCoreSupported} label={t('appUpdate.restartCore')} aria-describedby="app-update-core-hint" />
          <p id="app-update-core-hint" className="app-update-confirm-copy">
            {t(!info?.preserveCoreSupported ? 'appUpdate.restartRequired' : preserveCore ? 'appUpdate.preserveCoreHint' : 'appUpdate.restartCoreHint')}
          </p>
          <div className="app-update-dialog-actions">
            <button type="button" className="secondary-button" onClick={dismissConfirm}>
              {t('common.cancel')}
            </button>
            <button type="button" className="primary-button" onClick={() => void install(preserveCore)}>
              <Download size={15} aria-hidden="true" />
              {t(preserveCore ? 'appUpdate.installOnly' : 'appUpdate.installNow')}
            </button>
          </div>
        </>
      ) : (
        <>
          <p className="app-update-confirm-copy">{t(task.preserveCore ? 'appUpdate.preserveCoreHint' : 'appUpdate.restartCoreHint')}</p>
          <div className="install-dialog-phase">
            <span>{t('kernel.dialog.phase')}</span>
            <strong>{phaseLabel}</strong>
          </div>
          <div className={`install-progress-track ${percent === null ? 'unknown is-running' : ''}`}>
            <span
              className="install-progress-fill"
              style={percent === null ? undefined : { width: `${Math.max(0, Math.min(100, percent))}%` }}
            />
          </div>
          <div className="install-progress-meta">
            <strong>{percent === null ? t('kernel.dialog.unknownProgress') : `${percent.toFixed(1)}%`}</strong>
            {task.message ? <span>{task.message}</span> : null}
          </div>
          {error ? (
            <MessageNotice message={error} />
          ) : null}
          <button
            type="button"
            className="danger-button"
            disabled={!task.cancellable}
            onClick={() => void cancel()}
          >
            {task.cancellable ? t('appUpdate.cancelDownload') : (
              <><RefreshCw size={15} className="spin" aria-hidden="true" /> {phaseLabel}</>
            )}
          </button>
        </>
      )}
    </Dialog>
  );
}
