import { memo, useCallback, useState, type ReactNode } from 'react';
import { Check, LoaderCircle, X } from 'lucide-react';
import { MessageNotice } from '../appNotice';
import { Checkbox } from '../components/Checkbox';
import { useConfirmation } from '../components/ConfirmationDialog';
import { Dialog } from '../components/Dialog';
import { useI18n } from '../i18n';
import type { MessageKey, MessageVariables } from '../i18n/resources';
import { getCodexHistoryStatus, repairCodexSessionMetadata } from '../services/codexSessions';
import { codexRepairIncomplete, type CodexSessionRepairResult } from '../services/codexSessionState';

export const toErrorMessage = (error: unknown): string => (error instanceof Error ? error.message : String(error));
export const toggleSetItem = <T,>(current: ReadonlySet<T>, item: T, enabled: boolean): Set<T> => {
  const next = new Set(current);
  if (enabled) next.add(item); else next.delete(item);
  return next;
};

export async function confirmAndRepairHistory(
  t: ReturnType<typeof useI18n>['t'],
  ask: ReturnType<typeof useConfirmation>['askConfirmation'],
) {
  const { targetProvider } = await getCodexHistoryStatus();
  if (!await ask({
    title: t('agents.sessions.repairTitle'),
    message: t('agents.provider.historyChanged', { provider: targetProvider }),
    warning: t('agents.provider.historyWarning'),
    confirmText: t('agents.sessions.repairNow'), cancelText: t('agents.provider.syncLater'),
  })) return null;
  return repairCodexSessionMetadata({ expectedProvider: targetProvider });
}

export const formatRepairNotice = (
  t: (key: MessageKey, variables?: MessageVariables) => string,
  r: CodexSessionRepairResult,
  prefix?: string,
  warningSeparator = ' ',
): string => [
  prefix,
  t(codexRepairIncomplete(r) ? 'agents.sessions.repairIncomplete' : 'agents.sessions.repairResult', {
    provider: r.targetProvider, files: r.changedRolloutFiles, rows: r.sqliteRowsUpdated, skipped: r.skippedLockedFiles.length,
    checked: r.checkedFiles, pending: r.unresolvedFiles.length, remaining: r.mismatchedRows ?? '—',
  }),
  r.unresolvedFiles.slice(0, 3).join(warningSeparator),
  r.encryptedContentWarning,
  r.warnings.length ? r.warnings.join(warningSeparator) : '',
  r.backupPath ? t('agents.sessions.backupAt', { path: r.backupPath }) : '',
].filter(Boolean).join(' ');

export function useDialogStatus(initialLoading = true) {
  const [loading, setLoading] = useState(initialLoading);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const clear = useCallback(() => { setError(''); setNotice(''); }, []);
  return { loading, setLoading, saving, setSaving, error, setError, notice, setNotice, clear };
}
export type DialogStatus = ReturnType<typeof useDialogStatus>;

export function useCatalogDiscardGuard(dirty: boolean, saving: boolean, onClose: () => void) {
  const { t } = useI18n();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const confirmDiscard = useCallback(async () => (!dirty || askConfirmation({
    title: t('agents.catalog.unsaved'), message: t('agents.catalog.discardHint'),
    confirmText: t('agents.catalog.discard'), cancelText: t('agents.catalog.keepEditing'), variant: 'danger',
  })), [askConfirmation, dirty, t]);
  const requestClose = useCallback(async () => { if (!saving && await confirmDiscard()) onClose(); }, [confirmDiscard, onClose, saving]);
  return { confirmDiscard, requestClose, confirmationDialog };
}

export function CodexActionDialog({
  alert, className, titleId, describedBy, icon, title, showClose, busy, confirmDisabled, confirmTone = 'danger',
  confirmLabel, onClose, onConfirm, children,
}: {
  alert?: boolean; className: string; titleId: string; describedBy?: string; icon?: ReactNode; title: ReactNode;
  showClose?: boolean; busy?: boolean; confirmDisabled?: boolean; confirmTone?: 'primary' | 'danger';
  confirmLabel: ReactNode; onClose: () => void; onConfirm: () => void; children: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <Dialog alert={alert} className={`config-dialog ${className}`} labelledBy={titleId} describedBy={describedBy} onClose={onClose} closeDisabled={busy}>
      <div className="config-dialog-heading">
        <div>{icon}<h2 id={titleId}>{title}</h2></div>
        {showClose ? <button type="button" className="icon-button quiet ghost tiny-button" aria-label={t('common.close')} disabled={busy} onClick={onClose}><X size={16} /></button> : null}
      </div>
      {children}
      <div className="config-dialog-actions two-actions">
        <button type="button" className="secondary-button" disabled={busy} onClick={onClose}>{t('common.cancel')}</button>
        <button type="button" className={confirmTone === 'primary' ? 'primary-button' : 'danger-button'} disabled={busy || confirmDisabled} onClick={onConfirm}>{confirmLabel}</button>
      </div>
    </Dialog>
  );
}

export function CatalogDialogShell({
  className, titleId, title, subtitle, extraSubtitle, status, onRequestClose, sidebar, editor,
  footerClassName = 'codex-catalog-footer', footerLeft, footerHintClassName, footerActionsClassName,
  hint, footerExtraActions, saveDisabled, onSave, confirmationDialog,
}: {
  className?: string; titleId: string; title: ReactNode; subtitle: ReactNode; extraSubtitle?: ReactNode;
  status: DialogStatus; onRequestClose: () => void; sidebar: ReactNode; editor: ReactNode;
  footerClassName?: string; footerLeft?: ReactNode; footerHintClassName?: string; footerActionsClassName?: string;
  hint: string; footerExtraActions?: ReactNode; saveDisabled: boolean; onSave: () => void; confirmationDialog: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <Dialog className={['config-dialog codex-catalog-dialog', className].filter(Boolean).join(' ')} backdropClassName="codex-catalog-backdrop"
      labelledBy={titleId} onClose={onRequestClose} closeDisabled={status.saving} dismissOnBackdrop>
      <header className="config-dialog-heading codex-catalog-heading">
        <div><h2 id={titleId}>{title}</h2><p>{subtitle}</p>{extraSubtitle ? <p>{extraSubtitle}</p> : null}</div>
        <button type="button" className="icon-button quiet" onClick={onRequestClose} disabled={status.saving} aria-label={t('common.close')}><X size={18} aria-hidden="true" /></button>
      </header>
      <div className="surface-section codex-catalog-body">
        <aside className="codex-catalog-sidebar">{sidebar}</aside>
        <main className="codex-catalog-editor">{editor}</main>
      </div>
      <footer className={footerClassName}>
        {footerLeft}
        <div className={footerHintClassName}>
          {status.error ? <MessageNotice message={status.error} onDismiss={() => status.setError('')} /> : null}
          <MessageNotice tone="success" message={!status.error ? status.notice : null} onDismiss={() => status.setNotice('')} />
          <span>{hint}</span>
        </div>
        <div className={footerActionsClassName}>
          {footerExtraActions}
          <button type="button" className="secondary-button" onClick={onRequestClose} disabled={status.saving}>{t('common.cancel')}</button>
          <button type="button" className="primary-button" onClick={onSave} disabled={saveDisabled}>
            {status.saving ? <LoaderCircle size={15} className="spin" /> : null}{t(status.saving ? 'common.saving' : 'common.save')}
          </button>
        </div>
      </footer>
      {confirmationDialog}
    </Dialog>
  );
}

export const CatalogChoiceChips = memo(function CatalogChoiceChips({
  legend, options, selected, onToggle,
}: { legend: string; options: readonly string[]; selected: readonly string[]; onToggle: (value: string, checked: boolean) => void }) {
  return (
    <fieldset className="wide codex-catalog-choice-group surface-frame">
      <legend>{legend}</legend>
      <div className="codex-catalog-chips">
        {options.map((v) => {
          const on = selected.includes(v);
          return <label key={v} className={on ? 'selected' : ''}><Checkbox checked={on} onChange={(e) => onToggle(v, e.currentTarget.checked)} /><span>{on ? <Check size={13} /> : null}{v}</span></label>;
        })}
      </div>
    </fieldset>
  );
});
