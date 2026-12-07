import type { ReactNode } from 'react';
import { AlertCircle, Bug, Clock3, Database, FileText, FolderOpen, Gauge, HardDrive } from 'lucide-react';
import { Notice } from '../../components/Notice';
import { FloatingNotice, type useAppNotice } from '../../appNotice';
import { useI18n } from '../../i18n';
import type { CoreConfigSettings } from '../../services/coreSettings';
import { settingsMessages } from '../../services/settingsNavigation';
import { templateText } from '../../i18n/templateConfig';
import { NativeSkeleton, SettingToggleRow } from './SettingsPrimitives';

export type LoggingDraftState = {
  debug: boolean;
  commercialMode: boolean;
  loggingToFile: boolean;
  logsMaxTotalSize: string;
  errorLogsMaxFiles: string;
  usageStatistics: boolean;
  redisUsageRetention: string;
};

export function DiagnosticsSubpage({
  settings,
  draft,
  dirty,
  busy,
  pending,
  disabled,
  external,
  canOpenFileManager,
  error,
  feedback,
  onPatch,
  onOpenLogs,
}: {
  settings: CoreConfigSettings | null;
  draft: LoggingDraftState;
  dirty: boolean;
  busy: boolean;
  pending: boolean;
  disabled: boolean;
  external: boolean;
  canOpenFileManager: boolean;
  error: string;
  feedback: ReturnType<typeof useAppNotice>;
  onPatch: (patch: Partial<LoggingDraftState>) => void;
  onOpenLogs: () => void;
}) {
  const { t, locale } = useI18n();
  const st = (k: keyof typeof settingsMessages) => templateText(settingsMessages[k], locale);
  const remoteLogs = external || !canOpenFileManager;
  const rowClasses = { rowClass: 'config-diagnostics-setting', copyClass: 'config-diagnostics-setting-copy', iconClass: 'config-diagnostics-setting-icon' };

  const numberFields: Array<{ id: string; key: 'logsMaxTotalSize' | 'errorLogsMaxFiles' | 'redisUsageRetention'; icon: ReactNode; title: string; hint: string; min: string; max?: string }> = [
    { id: 'config-input-config-diagnostics-maxSize-title', key: 'logsMaxTotalSize', icon: <FileText size={17} />, title: t('config.diagnostics.maxSize.title'), hint: t('config.diagnostics.maxSize.hint'), min: '0' },
    { id: 'config-input-config-diagnostics-errorFiles-title', key: 'errorLogsMaxFiles', icon: <AlertCircle size={17} />, title: t('config.diagnostics.errorFiles.title'), hint: t('config.diagnostics.errorFiles.hint'), min: '0' },
    { id: 'config-input-config-diagnostics-redisRetention-title', key: 'redisUsageRetention', icon: <Clock3 size={17} />, title: t('config.diagnostics.redisRetention.title'), hint: t('config.diagnostics.redisRetention.hint'), min: '1', max: '3600' },
  ];

  return (
    <section id="config-native-logging" tabIndex={-1} className="panel surface-card config-diagnostics-panel">
      <div className="config-panel-heading">
        <div className="config-heading-title"><FileText size={18} aria-hidden="true" /><h2>{t('config.diagnostics.title')}</h2></div>
        <div className="config-heading-actions">
          {busy ? <span className="state-pill">{t('common.saving')}</span> : dirty ? <span className="state-pill">{t('config.network.unsaved')}</span> : null}
          <button
            type="button"
            className="secondary-button compact-button"
            disabled={disabled || (remoteLogs && !settings?.loggingToFile)}
            title={remoteLogs && !settings?.loggingToFile ? st('enableFileLogs') : undefined}
            onClick={onOpenLogs}
          >
            <FolderOpen size={15} aria-hidden="true" />
            {remoteLogs ? st('readLogs') : t('config.diagnostics.openLogs')}
          </button>
        </div>
      </div>

      {pending ? <NativeSkeleton /> : (
        <>
          <div className="config-diagnostics-list">
            <div className="config-diagnostics-toggle-grid">
              <SettingToggleRow {...rowClasses} id="config-diagnostics-debug" icon={<Bug size={17} />} title={t('config.diagnostics.debug.title')} description={t('config.diagnostics.debug.description')} checked={draft.debug} disabled={disabled} onChange={(debug) => onPatch({ debug })} />
              <SettingToggleRow {...rowClasses} id="config-diagnostics-commercial" icon={<Gauge size={17} />} title={t('config.diagnostics.commercial.title')} description={`${t('config.diagnostics.commercial.description')} ${t('config.diagnostics.commercial.warning')}`} checked={draft.commercialMode} disabled={disabled} onChange={(commercialMode) => onPatch({ commercialMode })} />
              <SettingToggleRow {...rowClasses} id="config-diagnostics-file-logging" icon={<HardDrive size={17} />} title={t('config.diagnostics.fileLogging.title')} description={t('config.diagnostics.fileLogging.description')} checked={draft.loggingToFile} disabled={disabled} onChange={(loggingToFile) => onPatch({ loggingToFile })} />
              <SettingToggleRow {...rowClasses} id="config-diagnostics-usage" icon={<Database size={17} />} title={t('config.diagnostics.usage.title')} description={t('config.diagnostics.usage.description')} checked={draft.usageStatistics} disabled={disabled} onChange={(usageStatistics) => onPatch({ usageStatistics })} />
            </div>
            <div className="config-diagnostics-fields">
              {numberFields.map((field) => (
                <div key={field.id} className={`config-diagnostics-field${disabled ? ' is-disabled' : ''}`}>
                  <label className="config-diagnostics-setting-copy" htmlFor={field.id}>
                    <span className="config-diagnostics-setting-icon" aria-hidden="true">{field.icon}</span>
                    <div><strong>{field.title}</strong><small>{field.hint}</small></div>
                  </label>
                  <input
                    id={field.id}
                    className="config-network-input"
                    type="number"
                    min={field.min}
                    max={field.max}
                    step="1"
                    value={draft[field.key]}
                    disabled={disabled}
                    onChange={(e) => onPatch({ [field.key]: e.currentTarget.value })}
                  />
                </div>
              ))}
            </div>
          </div>
          {settings && draft.commercialMode !== settings.commercialMode ? (
            <Notice tone="warn" icon={<AlertCircle size={16} />}>{st(external ? 'externalRestart' : 'restart')}</Notice>
          ) : null}
          {error ? <Notice tone="error" variant="text" className="config-form-message error">{error}</Notice> : null}
          <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
        </>
      )}
    </section>
  );
}
