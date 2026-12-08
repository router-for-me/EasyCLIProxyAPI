import { useEffect, useState } from 'react';
import { ArchiveRestore, LoaderCircle, X } from 'lucide-react';
import { Notice } from '../components/Notice';
import { Dialog } from '../components/Dialog';
import { useConfirmation } from '../components/ConfirmationDialog';
import { MessageNotice } from '../appNotice';
import { useI18n } from '../i18n';
import {
  listAgentConfigBackups, previewAgentConfigBackup, restoreAgentConfigBackup, deleteAgentConfigBackup,
  type AgentConfigBackupListing, type AgentConfigBackupVersion, type AgentConfigBackupPreview,
} from '../services/agents';
import './AgentConfigBackupDialog.css';

export function AgentConfigBackupDialog({ client, onClose, onRestored }: {
  client: string; onClose: () => void; onRestored: () => Promise<void>;
}) {
  const { t, formatDate } = useI18n();
  const [listing, setListing] = useState<AgentConfigBackupListing>({ versions: [] });
  const [selected, setSelected] = useState<AgentConfigBackupVersion | null>(null);
  const [preview, setPreview] = useState<AgentConfigBackupPreview | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState('');
  const { askConfirmation, confirmationDialog } = useConfirmation();

  useEffect(() => {
    let disposed = false;
    void listAgentConfigBackups({ client })
      .then((value) => { if (!disposed) setListing(value); })
      .catch((cause) => { if (!disposed) setError(String(cause)); })
      .finally(() => { if (!disposed) setBusy(false); });
    return () => { disposed = true; };
  }, [client]);

  const date = (v: AgentConfigBackupVersion) => {
    if (!v.createdAt) return v.id;
    const parsed = new Date(v.createdAt);
    return Number.isNaN(parsed.getTime()) ? v.id : formatDate(parsed, { dateStyle: 'short', timeStyle: 'medium' });
  };

  const choose = async (version: AgentConfigBackupVersion) => {
    setBusy(true); setError(''); setSelected(version); setPreview(null);
    try { if (version.restorable) setPreview(await previewAgentConfigBackup({ client, id: version.id })); }
    catch (cause) { setError(String(cause)); }
    finally { setBusy(false); }
  };

  const confirm = async (mode: 'restore' | 'delete') => {
    if (!selected || (mode === 'restore' && !preview)) return;
    const isRestore = mode === 'restore';
    const confirmed = await askConfirmation({
      title: t(isRestore ? 'agents.backup.restoreConfirm' : 'agents.backup.deleteConfirm', { version: date(selected) }),
      message: t(isRestore ? 'agents.backup.restoreWarning' : 'agents.backup.deleteWarning'),
      confirmText: t(isRestore ? 'agents.backup.confirmRestore' : 'agents.backup.confirmDelete'),
      variant: 'danger',
    });
    if (!confirmed) return;
    setBusy(true); setError('');
    try {
      if (isRestore) {
        await restoreAgentConfigBackup({ client, id: selected.id, revision: preview!.revision });
        await onRestored();
        onClose();
      } else {
        await deleteAgentConfigBackup({ client, id: selected.id });
        setSelected(null); setPreview(null);
        setListing(await listAgentConfigBackups({ client }));
      }
    } catch (cause) { setError(String(cause)); setPreview(null); }
    finally { setBusy(false); }
  };

  return (
    <Dialog className="agent-backup-modal" labelledBy="agent-backup-title" onClose={onClose} closeDisabled={busy}>
      <header>
        <h2 id="agent-backup-title"><ArchiveRestore size={20} />{t('agents.backup.button')}</h2>
        <button type="button" className="secondary-button" onClick={onClose} disabled={busy} aria-label={t('common.cancel')}><X size={18} /></button>
      </header>
      <p>{t('agents.backup.description')}</p>
      <div className="agent-backup-columns">
        <nav aria-label={t('agents.backup.versions')}>
          {!listing.versions.length && !busy && <p>{t('agents.backup.empty')}</p>}
          {listing.versions.map((v) => (
            <button type="button" key={v.id} disabled={busy} className={selected?.id === v.id ? 'active' : ''} onClick={() => void choose(v)}>
              <strong>{date(v)}</strong>
              <small>{t('agents.backup.files', { count: v.fileCount })}</small>
              {!v.restorable && <span>{t('agents.backup.invalid')}</span>}
            </button>
          ))}
        </nav>
        <section className="agent-backup-changes" aria-label={t('agents.backup.preview')}>
          {busy && <p role="status"><LoaderCircle size={16} className="spin" /> {t('agents.backup.loading')}</p>}
          {!selected && !busy && <p>{t('agents.backup.select')}</p>}
          {selected && <>
            <strong>{t('agents.backup.location')}</strong>
            <p className="agent-backup-path"><code>{selected.location}</code></p>
            {selected.error && <Notice tone="warn" variant="text">{selected.error}</Notice>}
            <ul className="agent-backup-files">{selected.files.map((f) => (
              <li key={f.path}><code>{f.path}</code><small>{f.exists === null ? t('agents.backup.invalid') : f.exists ? `${t('agents.backup.present')} · ${f.size ?? 0} B` : t('agents.backup.missing')}</small></li>
            ))}</ul>
            {preview && <p>{t(preview.differences.length ? 'agents.backup.overwrite' : 'agents.backup.unchanged')}</p>}
            {preview?.differences.filter((d) => d.field.startsWith('modelMappings')).map((d) => (
              <p key={`${d.file}:${d.field}`}>{t('agents.backup.mappingRestore')} <code>{d.field}</code></p>
            ))}
          </>}
        </section>
      </div>
      {error && <MessageNotice message={error} onDismiss={() => setError('')} />}
      <footer>
        <button type="button" className="secondary-button" disabled={busy} onClick={onClose}>{t('common.cancel')}</button>
        <button type="button" className="danger-button" disabled={busy || !selected} onClick={() => void confirm('delete')}>{t('agents.backup.delete')}</button>
        <button type="button" className="primary-button" disabled={busy || !preview} onClick={() => void confirm('restore')}>{t('agents.backup.restore')}</button>
      </footer>
      {confirmationDialog}
    </Dialog>
  );
}
