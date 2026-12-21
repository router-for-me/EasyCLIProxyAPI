import { createContext, useCallback, useContext, useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { AlertTriangle, LoaderCircle } from 'lucide-react';
import { useI18n } from '../i18n';
import { usePrivacyMask } from '../privacy';
import { Dialog } from './Dialog';
import { useDialogButton } from './useDialogButton';
import { Notice } from './Notice';

export type ConfirmationOptions = {
  title: string;
  message: string;
  confirmText?: string;
  cancelText?: string;
  busyText?: string;
  warning?: string;
  details?: { label: string; value: string }[];
  choice?: { label: string; options: { label: string; detail: string }[]; onSelect: (index: number) => void };
  variant?: 'primary' | 'danger';
  onConfirm?: () => Promise<void> | void;
};

type ConfirmationDialogProps = ConfirmationOptions & {
  onDecision: (confirmed: boolean) => void;
  busy?: boolean;
  error?: string | null;
};

export function ConfirmationDialog({
  title, message, confirmText, cancelText, busyText, warning, details, choice,
  variant = 'primary', busy = false, error, onConfirm, onDecision,
}: ConfirmationDialogProps) {
  const { t } = useI18n();
  const privacy = usePrivacyMask();
  const descriptionId = useId();
  const cancelRef = useRef<HTMLButtonElement>(null);
  const [submitting, setSubmitting] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const isBusy = busy || submitting;
  const shownError = error ?? localError;

  const cancel = () => { if (!isBusy) onDecision(false); };
  const confirm = async () => {
    if (isBusy) return;
    if (!onConfirm) { onDecision(true); return; }
    setSubmitting(true); setLocalError(null);
    try { await onConfirm(); onDecision(true); }
    catch (cause) { setLocalError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setSubmitting(false); }
  };

  const cancelEvents = useDialogButton(cancel);
  const confirmEvents = useDialogButton(confirm);

  return (
    <Dialog
      alert size="sm" className="config-dialog app-confirm-dialog" backdropClassName="app-confirm-backdrop"
      tone={variant === 'danger' ? 'danger' : undefined} title={title} icon={<AlertTriangle size={20} aria-hidden="true" />}
      describedBy={descriptionId} initialFocusRef={cancelRef} busy={isBusy || undefined} closeDisabled={isBusy}
      onClose={cancel} dismissOnBackdrop={!isBusy} actionsClassName="two-actions"
      actions={(
        <>
          <button ref={cancelRef} type="button" className="secondary-button" disabled={isBusy} {...cancelEvents}>{cancelText ?? t('common.cancel')}</button>
          <button type="button" className={variant === 'danger' ? 'danger-button' : 'primary-button'} disabled={isBusy} {...confirmEvents}>
            {isBusy ? <LoaderCircle size={14} className="spin" aria-hidden="true" /> : null}
            {isBusy ? (busyText ?? confirmText ?? t('common.confirm')) : (confirmText ?? t('common.confirm'))}
          </button>
        </>
      )}
    >
      <p id={descriptionId}>{privacy.text(message)}</p>
      {details?.length ? <dl className="app-confirm-details">{details.map((d) => <div key={d.label}><dt>{d.label}</dt><dd>{privacy.text(d.value)}</dd></div>)}</dl> : null}
      {choice && (
        <fieldset className="app-confirm-choice" disabled={isBusy}>
          <legend>{choice.label}</legend>
          {choice.options.map((option, index) => (
            <label key={index}>
              <input type="radio" name={descriptionId} defaultChecked={index === 0} onChange={() => choice.onSelect(index)} />
              <span>{option.label}</span>
              <span>{option.detail}</span>
            </label>
          ))}
        </fieldset>
      )}
      {warning ? <p className="app-confirm-warning">{privacy.text(warning)}</p> : null}
      {shownError ? <Notice tone="error">{privacy.text(shownError)}</Notice> : null}
    </Dialog>
  );
}

type PendingConfirmation = { id: number; options: ConfirmationOptions; resolve: (confirmed: boolean) => void };

export function useConfirmation() {
  const pendingRef = useRef<PendingConfirmation | null>(null);
  const nextIdRef = useRef(1);
  const mountedRef = useRef(true);
  const [pending, setPending] = useState<PendingConfirmation | null>(null);
  const askConfirmation = useCallback((options: ConfirmationOptions): Promise<boolean> => {
    if (!mountedRef.current) return Promise.resolve(false);
    pendingRef.current?.resolve(false);
    return new Promise((resolve) => {
      const request = { id: nextIdRef.current++, options, resolve };
      pendingRef.current = request;
      setPending(request);
    });
  }, []);
  const decide = useCallback((confirmed: boolean) => {
    if (!pending || pendingRef.current !== pending) return;
    pendingRef.current = null; setPending(null);
    pending.resolve(confirmed);
  }, [pending]);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; pendingRef.current?.resolve(false); pendingRef.current = null; };
  }, []);
  return {
    askConfirmation,
    confirmationDialog: pending ? <ConfirmationDialog key={`confirmation-${pending.id}`} {...pending.options} onDecision={decide} /> : null,
  };
}

const ConfirmationContext = createContext<((options: ConfirmationOptions) => Promise<boolean>) | null>(null);

export function ConfirmationProvider({ children }: { children: ReactNode }) {
  const { askConfirmation, confirmationDialog } = useConfirmation();
  return <ConfirmationContext.Provider value={askConfirmation}>{children}{confirmationDialog}</ConfirmationContext.Provider>;
}

export function useGlobalConfirmation() {
  const ask = useContext(ConfirmationContext);
  if (!ask) throw new Error('useGlobalConfirmation must be used inside ConfirmationProvider');
  return ask;
}
