import { FormEvent, useEffect, useRef, useState } from 'react';
import { AlertCircle, Check, Copy, Eye, EyeOff, KeyRound, Pencil, Plus, Trash2, X } from 'lucide-react';
import { Dialog } from '../../components/Dialog';
import { EmptyState } from '../../components/EmptyState';
import { Notice } from '../../components/Notice';
import { FloatingNotice, useAppNotice } from '../../appNotice';
import { useI18n } from '../../i18n';
import { copyTextToClipboard } from '../../services/clipboard';
import { addCoreApiKey, deleteCoreApiKey, updateCoreApiKey, type CoreApiKey, type CoreConfigSettings } from '../../services/coreSettings';
import { generateSecureApiKey } from '../configManagement/apiKey';
import { maskApiKey, SecretInput } from './SettingsPrimitives';

export function ApiKeySection({
  settings,
  pending,
  busy,
  visible,
  onMutate,
}: {
  settings: CoreConfigSettings | null;
  pending: boolean;
  busy: boolean;
  visible: boolean;
  onMutate: (action: 'add-key' | 'update-key' | 'delete-key', fn: () => Promise<CoreConfigSettings>, okMsg: string, feedback: ReturnType<typeof useAppNotice>) => Promise<boolean>;
}) {
  const { t } = useI18n();
  const feedback = useAppNotice();
  const [revealed, setRevealed] = useState<Record<string, boolean>>({});
  const [copiedIndex, setCopiedIndex] = useState<number | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [editingKey, setEditingKey] = useState<string | null>(null);
  const [deleteIndex, setDeleteIndex] = useState<number | null>(null);
  const [keyInput, setKeyInput] = useState('');
  const [remarkInput, setRemarkInput] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [formError, setFormError] = useState('');
  const [savingKind, setSavingKind] = useState<'add' | 'update' | 'delete' | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => () => { if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current); }, []);

  const mutationBusy = savingKind === 'add' || savingKind === 'update';
  const disabled = pending || settings === null || busy || savingKind !== null;
  const selectedDeleteKey = deleteIndex === null ? '' : settings?.apiKeys[deleteIndex]?.apiKey || '';
  const deletingLastKey = deleteIndex !== null && settings?.apiKeys.length === 1;

  const openModal = (entry?: CoreApiKey) => {
    feedback.clearNotice();
    setEditingKey(entry ? entry.apiKey : null);
    setKeyInput(entry ? entry.apiKey : '');
    setRemarkInput(entry ? entry.remark : '');
    setShowKey(false);
    setFormError('');
    setDialogOpen(true);
  };

  const closeModal = () => {
    if (mutationBusy) return;
    setDialogOpen(false);
    setEditingKey(null);
    setFormError('');
  };

  const generateKey = () => {
    const bytes = new Uint8Array(24);
    crypto.getRandomValues(bytes);
    setKeyInput(`sk-${Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')}`);
    setShowKey(true);
    setFormError('');
  };

  const regenerateLegacy = async (entry: CoreApiKey) => {
    if (busy || savingKind !== null) return;
    setSavingKind('update');
    try {
      await onMutate(
        'update-key',
        () => updateCoreApiKey({ originalApiKey: entry.apiKey, apiKey: generateSecureApiKey(), remark: entry.remark }),
        t('config.notice.keyUpdated'),
        feedback,
      );
    } finally {
      setSavingKind(null);
    }
  };

  const submitKey = async (event: FormEvent) => {
    event.preventDefault();
    const apiKey = keyInput.trim();
    if (!apiKey) { setFormError(t('config.error.emptyKey')); return; }
    if (!/^[\x21-\x7e]+$/.test(apiKey)) { setFormError(t('config.error.invalidKey')); return; }
    if (settings?.apiKeys.some((e) => e.apiKey === apiKey && e.apiKey !== editingKey)) { setFormError(t('config.error.duplicateKey')); return; }
    const remark = remarkInput.trim();
    if (remark.length > 80) { setFormError(t('config.error.remarkTooLong')); return; }
    const editing = editingKey !== null;
    setSavingKind(editing ? 'update' : 'add');
    try {
      const saved = await onMutate(
        editing ? 'update-key' : 'add-key',
        () => (editing ? updateCoreApiKey({ originalApiKey: editingKey!, apiKey, remark }) : addCoreApiKey({ apiKey, remark })),
        editing ? t('config.notice.keyUpdated') : t('config.notice.keyAdded'),
        feedback,
      );
      if (saved) { setDialogOpen(false); setEditingKey(null); setKeyInput(''); setRemarkInput(''); }
    } finally {
      setSavingKind(null);
    }
  };

  const confirmDelete = async () => {
    if (deleteIndex === null) return;
    setSavingKind('delete');
    try {
      const deleted = await onMutate('delete-key', () => deleteCoreApiKey({ apiKey: selectedDeleteKey }), t('config.notice.keyDeleted'), feedback);
      if (deleted) setDeleteIndex(null);
    } finally {
      setSavingKind(null);
    }
  };

  const copyKey = async (apiKey: string, index: number) => {
    feedback.clearNotice();
    try {
      await copyTextToClipboard(apiKey);
      setCopiedIndex(index);
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => { setCopiedIndex(null); copyTimerRef.current = null; }, 1800);
    } catch {
      feedback.showNotice({ key: 'config.notice.keyCopyFailed' }, 'error');
    }
  };

  const legacyEntry = !pending ? settings?.apiKeys.find((e) => e.apiKey.trim() === '123456') : undefined;

  return (
    <>
      <section id="config-native-keys" tabIndex={-1} className="panel surface-card config-keys-panel">
        <div className="config-panel-heading">
          <div className="config-heading-title">
            <KeyRound size={18} aria-hidden="true" />
            <h2>{t('config.keys.title')}</h2>
          </div>
          <div className="config-heading-actions">
            {mutationBusy ? <span className="state-pill">{t('common.saving')}</span> : null}
            <span className="config-count" aria-label={t('config.keys.count')}>{settings ? settings.apiKeys.length : '—'}</span>
            <button type="button" className="icon-button" onClick={() => openModal()} disabled={disabled} title={t('config.keys.add')} aria-label={t('config.keys.add')}>
              <Plus size={18} aria-hidden="true" />
            </button>
          </div>
        </div>

        <div className="config-key-list" aria-busy={pending || undefined}>
          {legacyEntry ? (
            <Notice
              tone="warn"
              className="config-security-notice"
              action={
                <button type="button" className="secondary-button compact-button" disabled={disabled} onClick={() => void regenerateLegacy(legacyEntry)}>
                  {t('ui.config.security.regenerateNow')}
                </button>
              }
            >
              {t('ui.config.security.legacyApiKeyWarn')}
            </Notice>
          ) : null}
          {pending ? (
            Array.from({ length: 5 }, (_, index) => (
              <div className="config-key-row skeleton" key={index} aria-hidden="true"><span /><span /></div>
            ))
          ) : settings && settings.apiKeys.length > 0 ? (
            settings.apiKeys.map((entry, index) => {
              const rowId = `${index}-${entry.apiKey}`;
              const isRevealed = Boolean(revealed[rowId]);
              const displayKey = isRevealed ? entry.apiKey : maskApiKey(entry.apiKey);
              return (
                <div className="config-key-row" key={rowId}>
                  <div className="config-key-identity">
                    <span className="config-key-index">{String(index + 1).padStart(2, '0')}</span>
                    <div className="config-key-details">
                      <div className="config-key-label-line">
                        <strong title={entry.remark || t('config.keys.noRemark')}>{entry.remark || t('config.keys.noRemark')}</strong>
                      </div>
                      <code className={isRevealed ? 'is-revealed' : ''} title={displayKey}>{displayKey}</code>
                    </div>
                  </div>
                  <div className="config-key-actions">
                    <button
                      type="button"
                      className={`icon-button quiet small-button${isRevealed ? ' is-revealed' : ''}`}
                      onClick={() => setRevealed((prev) => ({ ...prev, [rowId]: !prev[rowId] }))}
                      disabled={disabled}
                      aria-pressed={isRevealed}
                      title={isRevealed ? t('config.keys.hide') : t('config.keys.show')}
                      aria-label={isRevealed ? t('config.keys.hide') : t('config.keys.show')}
                    >
                      {isRevealed ? <Eye size={15} strokeWidth={1.75} aria-hidden="true" /> : <EyeOff size={15} strokeWidth={1.75} aria-hidden="true" />}
                    </button>
                    <button
                      type="button"
                      className="icon-button quiet small-button"
                      onClick={() => void copyKey(entry.apiKey, index)}
                      disabled={disabled}
                      title={copiedIndex === index ? t('config.notice.keyCopied') : t('config.keys.copy')}
                      aria-label={copiedIndex === index ? t('config.notice.keyCopied') : t('config.keys.copyNth', { number: index + 1 })}
                    >
                      {copiedIndex === index ? <Check size={15} aria-hidden="true" /> : <Copy size={15} aria-hidden="true" />}
                    </button>
                    <button type="button" className="icon-button quiet small-button" onClick={() => openModal(entry)} disabled={disabled} title={t('config.keys.edit')} aria-label={t('config.keys.editNth', { number: index + 1 })}>
                      <Pencil size={15} aria-hidden="true" />
                    </button>
                    <button type="button" className="icon-button danger small-button" onClick={() => setDeleteIndex(index)} disabled={disabled} title={t('config.keys.delete')} aria-label={t('config.keys.deleteNth', { number: index + 1 })}>
                      <Trash2 size={15} aria-hidden="true" />
                    </button>
                  </div>
                </div>
              );
            })
          ) : (
            <EmptyState
              className="config-empty-list"
              icon={<KeyRound size={26} />}
              title={t('config.keys.empty')}
              action={
                <button type="button" className="primary-button compact-button" disabled={disabled} onClick={() => openModal()}>
                  <Plus size={15} aria-hidden="true" />
                  <span>{t('config.keys.add')}</span>
                </button>
              }
            />
          )}
        </div>
        {!dialogOpen && deleteIndex === null && visible ? <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} /> : null}
      </section>

      {dialogOpen ? (
        <Dialog as="form" className="config-dialog config-api-key-dialog" labelledBy="add-api-key-title" onSubmit={(e) => void submitKey(e)} onClose={closeModal} closeDisabled={mutationBusy} dismissOnBackdrop>
          <div className="config-dialog-heading">
            <div>
              <KeyRound size={19} aria-hidden="true" />
              <h2 id="add-api-key-title">{editingKey === null ? t('config.keys.addTitle') : t('config.keys.editTitle')}</h2>
            </div>
            <button type="button" className="icon-button quiet" onClick={closeModal} disabled={mutationBusy} title={t('common.close')} aria-label={t('common.close')}>
              <X size={18} aria-hidden="true" />
            </button>
          </div>
          <div className="config-dialog-field">
            <label htmlFor="config-dialog-api-key-input">{t('config.keys.label')}</label>
            <SecretInput
              id="config-dialog-api-key-input"
              autoFocus
              value={keyInput}
              revealed={showKey}
              onToggleReveal={() => setShowKey((v) => !v)}
              onChange={(v) => { setKeyInput(v); setFormError(''); }}
              disabled={mutationBusy}
              invalid={Boolean(formError)}
              placeholder="sk-..."
              showLabel={t('config.keys.show')}
              hideLabel={t('config.keys.hide')}
              iconSize={17}
            />
          </div>
          <label className="config-dialog-field">
            <span>{t('config.keys.remark')}</span>
            <input className="config-dialog-text-input" type="text" value={remarkInput} maxLength={80} onChange={(e) => { setRemarkInput(e.currentTarget.value); setFormError(''); }} disabled={mutationBusy} placeholder={t('config.keys.remarkPlaceholder')} />
          </label>
          <div className={`config-form-message ${formError ? 'error' : ''}`}>{formError || ' '}</div>
          <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
          <div className="config-dialog-actions">
            <button type="button" className="secondary-button" onClick={generateKey} disabled={mutationBusy}>{t('config.keys.generate')}</button>
            <button type="submit" className="primary-button" disabled={mutationBusy}>
              {editingKey === null ? <Plus size={16} aria-hidden="true" /> : <Check size={16} aria-hidden="true" />}
              {mutationBusy ? (editingKey === null ? t('config.keys.adding') : t('common.saving')) : (editingKey === null ? t('common.add') : t('common.save'))}
            </button>
          </div>
        </Dialog>
      ) : null}

      {deleteIndex !== null ? (
        <Dialog as="div" alert className={`config-dialog config-delete-dialog ${deletingLastKey ? 'has-warning' : ''}`} labelledBy="delete-api-key-title" onClose={() => setDeleteIndex(null)} closeDisabled={savingKind === 'delete'} dismissOnBackdrop>
          <div className="config-dialog-heading">
            <div><Trash2 size={19} aria-hidden="true" /><h2 id="delete-api-key-title">{t('config.keys.deleteTitle')}</h2></div>
          </div>
          <code className="config-delete-key">{maskApiKey(selectedDeleteKey)}</code>
          <FloatingNotice key={feedback.revision} notice={feedback.notice} onDismiss={feedback.clearNotice} />
          {deletingLastKey ? <Notice tone="error" icon={<AlertCircle size={17} />}>{t('config.keys.deleteAllWarning')}</Notice> : null}
          <div className="config-dialog-actions two-actions">
            <button type="button" className="secondary-button" onClick={() => setDeleteIndex(null)} disabled={savingKind === 'delete'}>{t('common.cancel')}</button>
            <button type="button" className="danger-button" onClick={() => void confirmDelete()} disabled={savingKind === 'delete'}>
              <Trash2 size={16} aria-hidden="true" />
              {savingKind === 'delete' ? t('common.deleting') : t('common.delete')}
            </button>
          </div>
        </Dialog>
      ) : null}
    </>
  );
}
