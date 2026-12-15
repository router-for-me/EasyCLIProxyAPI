import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Archive, ArrowLeft, ArrowRight, Database, FileText, LoaderCircle, RefreshCw, ScanSearch, ShieldCheck, Trash2, TriangleAlert } from 'lucide-react';
import { MessageNotice } from '../appNotice';
import { Checkbox } from '../components/Checkbox';
import { EmptyState } from '../components/EmptyState';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { useConfirmation } from '../components/ConfirmationDialog';
import { applyCodexSessionIndexCleanup, deleteCodexSessions, listCodexSessions, previewCodexSessionIndexCleanup } from '../services/codexSessions';
import { codexRepairIncomplete, codexSessionPageCounts, retainVisibleCodexSessionIds, type CodexSessionPage, type CodexSessionRepairProgress, type CodexSessionSummary, type SessionIndexCleanupPreview } from '../services/codexSessionState';
import { onCodexSessionRepairProgress } from '../services/events';
import { formatCachedDate } from '../services/intlCache';
import { CodexActionDialog, confirmAndRepairHistory, formatRepairNotice, toErrorMessage, toggleSetItem } from './CodexCatalogShared';
import { CodexSessionContextEditor } from './CodexSessionContextEditor';

type PanelNotice = { kind: 'success' | 'warning' | 'error'; message: string };
type PendingDelete = { ids: string[]; title: string; description: string; backup: boolean };
type CleanupModal = { preview: SessionIndexCleanupPreview; selected: Set<string> };
type Operation = 'delete' | 'repair' | 'preview' | 'cleanup' | null;

const PAGE_SIZE = 50;
const SESSION_DATE_OPTS: Intl.DateTimeFormatOptions = { dateStyle: 'medium', timeStyle: 'short' };
const INITIAL_PROGRESS: CodexSessionRepairProgress = { phase: 'scanning', percent: 0, processed: 0, total: 0 };
let sessionViewCache = { offset: 0, selectionMode: false, selectedIds: new Set<string>() };

const SessionRow = memo(function SessionRow({
  session, locale, selectionMode, selected, busy, onToggle, onEdit, onDelete,
}: {
  session: CodexSessionSummary; locale: string; selectionMode: boolean; selected: boolean; busy: boolean;
  onToggle: (id: string, checked: boolean) => void; onEdit: (id: string) => void; onDelete: (targets: CodexSessionSummary[]) => void;
}) {
  const { t } = useI18n();
  return <article className={`codex-session-row ${selected ? 'selected' : ''}`}>
    {selectionMode ? <label className="codex-session-checkbox"><Checkbox checked={selected} aria-label={t('agents.sessions.selectSession', { title: session.title || session.id })} onChange={(e) => onToggle(session.id, e.currentTarget.checked)} /></label> : null}
    <div className="codex-session-main"><strong>{session.title || t('agents.sessions.untitled')}</strong><code>{session.id}</code><span title={session.cwd}>{session.cwd || t('agents.sessions.noProject')}</span></div>
    <div className="codex-session-meta">
      <span className={session.archived ? 'archived' : 'active'}>{t(session.archived ? 'agents.sessions.archivedBadge' : 'agents.sessions.activeBadge')}</span>
      <small>{session.modelProvider || t('agents.sessions.noProvider')}</small>
      <time>{session.updatedAtMs ? formatCachedDate(locale, session.updatedAtMs, SESSION_DATE_OPTS) : t('agents.sessions.noTime')}</time>
    </div>
    <div className="codex-session-actions">
      <button type="button" className="secondary-button small-button codex-session-context-button" disabled={busy} onClick={() => onEdit(session.id)} title={t('agents.sessions.editContext')}><FileText size={14} /><span>{t('agents.sessions.editContext')}</span></button>
      <button type="button" className="danger-button small-button codex-session-delete-button" disabled={busy} onClick={() => onDelete([session])}><Trash2 size={14} />{t('common.delete')}</button>
    </div>
  </article>;
});

export function CodexSessionsPanel() {
  const { locale, t } = useI18n();
  const { askConfirmation, confirmationDialog } = useConfirmation();
  const [page, setPage] = useState<CodexSessionPage | null>(null);
  const [loading, setLoading] = useState(true);
  const [operation, setOperation] = useState<Operation>(null);
  const [notice, setNotice] = useState<PanelNotice | null>(null);
  const [selectionMode, setSelectionMode] = useState(() => sessionViewCache.selectionMode);
  const [selectedIds, setSelectedIds] = useState(() => new Set(sessionViewCache.selectedIds));
  const [pendingDelete, setPendingDelete] = useState<PendingDelete | null>(null);
  const [editingSessionId, setEditingSessionId] = useState<string | null>(null);
  const [cleanup, setCleanup] = useState<CleanupModal | null>(null);
  const [repairProgress, setRepairProgress] = useState<CodexSessionRepairProgress>(INITIAL_PROGRESS);
  const mountedRef = useRef(false);
  const loadRequestRef = useRef(0);
  const initialOffsetRef = useRef(sessionViewCache.offset);

  useEffect(() => { mountedRef.current = true; return () => { mountedRef.current = false; loadRequestRef.current += 1; }; }, []);
  useEffect(() => { sessionViewCache = { offset: page?.offset ?? initialOffsetRef.current, selectionMode, selectedIds: new Set(selectedIds) }; }, [page, selectionMode, selectedIds]);

  const loadPage = useCallback(async (offset = 0, silent = false): Promise<CodexSessionPage | null> => {
    if (!mountedRef.current) return null;
    const reqId = ++loadRequestRef.current;
    if (!silent) { setLoading(true); setNotice((cur) => (cur?.kind === 'error' ? null : cur)); }
    try {
      const res = await listCodexSessions({ request: { offset, limit: PAGE_SIZE } });
      if (!mountedRef.current || reqId !== loadRequestRef.current) return null;
      if (!res.sessions.length && res.offset > 0) return await loadPage(Math.max(0, res.offset - res.limit), silent);
      setPage(res); setSelectedIds((cur) => retainVisibleCodexSessionIds(cur, res.sessions));
      if (!silent && res.warnings.length) setNotice({ kind: 'warning', message: res.warnings.join('；') });
      return res;
    } catch (error) {
      if (mountedRef.current && reqId === loadRequestRef.current) setNotice({ kind: 'error', message: t('agents.sessions.loadFailed', { error: toErrorMessage(error) }) });
      return null;
    } finally { if (!silent && mountedRef.current && reqId === loadRequestRef.current) setLoading(false); }
  }, [t]);

  useEffect(() => { void loadPage(sessionViewCache.offset); }, [loadPage]);
  useEffect(() => {
    let disposed = false; let stop: (() => void) | undefined;
    void onCodexSessionRepairProgress((e) => { if (!disposed) setRepairProgress(e.payload); }).then((u) => { if (disposed) u(); else stop = u; }).catch(() => undefined);
    return () => { disposed = true; stop?.(); };
  }, []);

  const sessions = page?.sessions ?? [];
  const pageCounts = useMemo(() => codexSessionPageCounts(sessions), [sessions]);
  const pageLimit = page?.limit ?? PAGE_SIZE;
  const currentOffset = page?.offset ?? initialOffsetRef.current;
  const currentPage = Math.floor(currentOffset / pageLimit) + 1;
  const selectedSessions = useMemo(() => sessions.filter((s) => selectedIds.has(s.id)), [selectedIds, sessions]);
  const busy = operation !== null;

  const toggleSelected = useCallback((id: string, checked: boolean) => setSelectedIds((cur) => toggleSetItem(cur, id, checked)), []);
  const requestDelete = useCallback((targets: CodexSessionSummary[]) => {
    if (!targets.length) return;
    const preview = targets.slice(0, 6).map((s) => s.title || s.id).join('、');
    const extra = Math.max(0, targets.length - 6);
    setPendingDelete({
      ids: targets.map((s) => s.id), backup: true,
      title: targets.length === 1 ? t('agents.sessions.deleteOneTitle') : t('agents.sessions.deleteManyTitle', { count: targets.length }),
      description: targets.length === 1 ? t('agents.sessions.deleteOneDescription', { title: preview })
        : t('agents.sessions.deleteManyDescription', { count: targets.length, preview, extra: extra > 0 ? t('agents.sessions.deleteMore', { count: extra }) : '' }),
    });
  }, [t]);

  const runOp = async (op: Exclude<Operation, null>, errorKey: MessageKey, task: () => Promise<void>, onError?: () => void) => {
    setOperation(op); setNotice(null);
    try { await task(); } catch (error) { onError?.(); setNotice({ kind: 'error', message: t(errorKey, { error: toErrorMessage(error) }) }); }
    finally { setOperation(null); }
  };

  const confirmDelete = () => {
    if (!pendingDelete) return;
    const { ids, backup } = pendingDelete;
    setPendingDelete(null);
    void runOp('delete', 'agents.sessions.deleteFailed', async () => {
      const res = await deleteCodexSessions({ request: { sessionIds: ids, skipBackup: !backup } });
      const failed = res.results.filter((i) => i.status !== 'deleted' && i.status !== 'partial');
      const partial = res.results.filter((i) => i.status === 'partial');
      const backupPath = res.results.find((i) => i.backupPath)?.backupPath;
      const details = [...partial, ...failed].map((i) => `${i.sessionId}: ${i.message}`).join('；');
      setNotice({
        kind: failed.length ? (res.deletedCount > 0 ? 'warning' : 'error') : partial.length ? 'warning' : 'success',
        message: t('agents.sessions.deleteResult', { deleted: res.deletedCount, failed: res.failedCount, details: details ? ` ${details}` : '', backup: backupPath ? t('agents.sessions.backupAt', { path: backupPath }) : '' }),
      });
      setSelectedIds(new Set()); setSelectionMode(false); await loadPage(currentOffset, true);
    });
  };

  const repairSessions = () => {
    setRepairProgress({ phase: 'scanning', percent: 4, processed: 0, total: 0 });
    void runOp('repair', 'agents.sessions.repairFailed', async () => {
      const res = await confirmAndRepairHistory(t, askConfirmation);
      if (!res) return;
      setNotice({ kind: res.encryptedContentWarning || codexRepairIncomplete(res) ? 'warning' : 'success', message: formatRepairNotice(t, res, undefined, '；') });
      await loadPage(currentOffset, true);
    });
  };

  const previewCleanup = () => void runOp('preview', 'agents.sessions.cleanupPreviewFailed', async () => {
    const preview = await previewCodexSessionIndexCleanup();
    if (!preview.candidates.length) { setCleanup(null); setNotice({ kind: 'success', message: t('agents.sessions.cleanupNoCandidates') }); }
    else setCleanup({ preview, selected: new Set() });
  });

  const applyCleanup = () => {
    if (!cleanup || !cleanup.selected.size) return;
    const { preview, selected } = cleanup;
    void runOp('cleanup', 'agents.sessions.cleanupFailed', async () => {
      const res = await applyCodexSessionIndexCleanup({ request: { snapshotSha256: preview.snapshotSha256, threadIds: Array.from(selected) } });
      setCleanup(null);
      setNotice({ kind: 'success', message: t('agents.sessions.cleanupResult', { count: res.prunedEntries, backup: res.backupPath ? t('agents.sessions.backupAt', { path: res.backupPath }) : '' }) });
    }, () => setCleanup(null));
  };

  if (editingSessionId) return <CodexSessionContextEditor sessionId={editingSessionId} onBack={() => setEditingSessionId(null)} onSessionUpdated={() => void loadPage(currentOffset, true)} />;

  const metrics: Array<[MessageKey, number]> = [['agents.sessions.total', page?.totalCount ?? sessions.length], ['agents.sessions.active', pageCounts.active], ['agents.sessions.archived', pageCounts.archived]];
  const repairBtns = [['preview', ScanSearch, 'agents.sessions.scanningIndex', 'agents.sessions.scanIndex', busy || loading, previewCleanup], ['repair', ShieldCheck, 'agents.sessions.repairing', 'agents.sessions.repairNow', busy, repairSessions]] as const;

  return (
    <div className="codex-sessions-page">
      {confirmationDialog}
      <section className="surface-section surface-muted codex-session-overview">
        <div className="codex-session-overview-head">
          <div><strong>{t('agents.sessions.title')}</strong><span>{t('agents.sessions.description')}</span></div>
          <button type="button" className="secondary-button small-button" disabled={busy || loading} onClick={() => void loadPage(currentOffset)}><RefreshCw size={15} className={loading ? 'spin' : ''} />{t('agents.sessions.refresh')}</button>
        </div>
        <div className="codex-session-metrics">
          {metrics.map(([key, value]) => <div key={key}><span>{t(key)}</span><strong>{value}</strong></div>)}
          <div className="codex-session-database-metric" title={page?.databasePaths.join('\n') || page?.codexHome}><span><Database size={13} />{t('agents.sessions.database')}</span><strong>{page?.databasePaths[0] || t('agents.sessions.databaseMissing')}</strong></div>
        </div>
        <div className="surface-section codex-session-repair-panel">
          <div className="codex-session-repair-copy"><ShieldCheck size={18} /><div><strong>{t('agents.sessions.repairTitle')}</strong><span>{t('agents.sessions.repairDescription')}</span></div></div>
          <div className="codex-session-repair-actions">
            {repairBtns.map(([op, Icon, activeKey, idleKey, disabled, onClick]) => <button key={op} type="button" className="secondary-button small-button" disabled={disabled} onClick={onClick}>{operation === op ? <LoaderCircle size={15} className="spin" /> : <Icon size={15} />}{t(operation === op ? activeKey : idleKey)}</button>)}
          </div>
          {operation === 'repair' ? <div className="codex-session-repair-progress">
            <div><span>{t(`agents.sessions.progress.${repairProgress.phase}` as MessageKey)}{repairProgress.total > 0 ? ` · ${t('agents.sessions.progressCount', { processed: repairProgress.processed, total: repairProgress.total })}` : ''}</span><strong>{repairProgress.percent}%</strong></div>
            <div className="codex-session-progress-track" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={repairProgress.percent}><i style={{ width: `${repairProgress.percent}%` }} /></div>
          </div> : null}
        </div>
      </section>

      <MessageNotice message={notice?.message} tone={notice?.kind === 'warning' ? 'info' : notice?.kind ?? 'info'} onDismiss={() => setNotice(null)} />

      <section className="surface-section codex-session-list-section">
        <div className="codex-session-list-head">
          <div><strong>{t('agents.sessions.localSessions')}</strong><span>{t('agents.sessions.pageDescription', { page: currentPage, size: pageLimit })}</span></div>
          <div className="codex-session-selection-actions">
            {selectionMode ? <>
              <span>{t('agents.sessions.selected', { count: selectedSessions.length })}</span>
              <button type="button" className="secondary-button small-button" disabled={busy || !sessions.length || selectedSessions.length === sessions.length} onClick={() => setSelectedIds(new Set(sessions.map((s) => s.id)))}>{t('agents.sessions.selectAll')}</button>
              <button type="button" className="secondary-button small-button" disabled={busy || !selectedIds.size} onClick={() => setSelectedIds(new Set())}>{t('agents.sessions.clearSelection')}</button>
              <button type="button" className="danger-button small-button" disabled={busy || !selectedSessions.length} onClick={() => requestDelete(selectedSessions)}><Trash2 size={14} />{t('agents.sessions.deleteSelected')}</button>
            </> : null}
            <button type="button" className="secondary-button small-button" disabled={busy || (!selectionMode && !sessions.length)} onClick={() => { setSelectionMode((c) => !c); setSelectedIds(new Set()); }}>{t(selectionMode ? 'common.cancel' : 'agents.sessions.multiSelect')}</button>
          </div>
        </div>
        {loading ? <EmptyState variant="box" className="codex-session-empty" icon={<LoaderCircle size={22} className="spin" />}>{t('agents.sessions.loading')}</EmptyState>
          : !sessions.length ? <EmptyState variant="box" className="codex-session-empty" icon={<Archive size={22} />}>{t('agents.sessions.empty')}</EmptyState>
          : <div className="surface-section codex-session-list">{sessions.map((s) => <SessionRow key={s.id} session={s} locale={locale} selectionMode={selectionMode} selected={selectedIds.has(s.id)} busy={busy} onToggle={toggleSelected} onEdit={setEditingSessionId} onDelete={requestDelete} />)}</div>}
        <div className="codex-session-pagination">
          <button type="button" className="secondary-button" aria-label={t('agents.sessions.previousPage')} title={t('agents.sessions.previousPage')} disabled={busy || loading || !page || page.offset === 0} onClick={() => void loadPage(Math.max(0, currentOffset - pageLimit))}><ArrowLeft size={15} /></button>
          <span>{t('agents.sessions.pageNumber', { page: currentPage })}</span>
          <button type="button" className="secondary-button" aria-label={t('agents.sessions.nextPage')} title={t('agents.sessions.nextPage')} disabled={busy || loading || !page?.hasMore} onClick={() => void loadPage(currentOffset + pageLimit)}><ArrowRight size={15} /></button>
        </div>
      </section>

      {pendingDelete ? <CodexActionDialog alert className="codex-session-dialog" titleId="codex-session-delete-title" icon={<TriangleAlert size={19} />} title={pendingDelete.title} busy={operation === 'delete'} confirmLabel={<><Trash2 size={15} />{t(pendingDelete.backup ? 'agents.sessions.confirmDelete' : 'agents.sessions.confirmDeleteWithoutBackup')}</>} onClose={() => setPendingDelete(null)} onConfirm={confirmDelete}>
        <div className="codex-session-delete-content">
          <p>{pendingDelete.description}</p>
          <label className="codex-session-delete-backup"><Checkbox checked={pendingDelete.backup} onChange={(e) => { const backup = e.currentTarget.checked; setPendingDelete((p) => (p ? { ...p, backup } : p)); }} /><span>{t('agents.sessions.backupBeforeDelete')}</span></label>
          {!pendingDelete.backup ? <p>{t('agents.sessions.deleteWithoutBackupWarning')}</p> : null}
        </div>
      </CodexActionDialog> : null}

      {cleanup ? <CodexActionDialog className="codex-session-cleanup-dialog" titleId="codex-session-cleanup-title" icon={<TriangleAlert size={19} />} title={t('agents.sessions.cleanupTitle')} showClose busy={operation === 'cleanup'} confirmDisabled={!cleanup.selected.size} confirmLabel={<>{operation === 'cleanup' ? <LoaderCircle size={15} className="spin" /> : <Trash2 size={15} />}{t('agents.sessions.cleanupConfirm', { count: cleanup.selected.size })}</>} onClose={() => setCleanup(null)} onConfirm={applyCleanup}>
        <p>{t('agents.sessions.cleanupDescription', { count: cleanup.preview.candidates.length })}</p>
        <label className="codex-session-cleanup-select-all">
          <Checkbox checked={cleanup.selected.size === cleanup.preview.candidates.length && cleanup.preview.candidates.length > 0} indeterminate={cleanup.selected.size > 0 && cleanup.selected.size < cleanup.preview.candidates.length} onChange={(e) => { const checked = e.currentTarget.checked; setCleanup((c) => (c ? { ...c, selected: checked ? new Set(c.preview.candidates.map((x) => x.id)) : new Set() } : c)); }} />
          <span>{t('agents.sessions.cleanupSelectAll')}</span>
        </label>
        <div className="surface-section codex-session-cleanup-list">
          {cleanup.preview.candidates.map((item) => <label key={item.id}><Checkbox checked={cleanup.selected.has(item.id)} onChange={(e) => { const checked = e.currentTarget.checked; setCleanup((c) => (c ? { ...c, selected: toggleSetItem(c.selected, item.id, checked) } : c)); }} /><span><strong>{item.threadName || t('agents.sessions.untitled')}</strong><code>{item.id}</code><small>{item.updatedAt}</small></span></label>)}
        </div>
      </CodexActionDialog> : null}
    </div>
  );
}
