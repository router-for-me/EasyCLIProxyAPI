import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AlertCircle, ArrowLeft, Bot, Brain, Check, ChevronDown, ChevronUp, Clock, Copy, Cpu, Download, ExternalLink, FileText, Folder, LoaderCircle, Plus, RefreshCw, Save, ShieldAlert, Trash2, Undo, User, Wrench } from 'lucide-react';
import { EmptyState } from '../components/EmptyState';
import { Notice } from '../components/Notice';
import { SearchInput } from '../components/SearchInput';
import { Switch } from '../components/Switch';
import { useI18n } from '../i18n';
import type { MessageKey } from '../i18n/resources';
import { APP_NAVIGATION_REQUEST_EVENT, type AppNavigationRequest } from '../navigation';
import { copyTextToClipboard } from '../services/clipboard';
import { getCodexSessionContext, openCodexSessionRollout, saveCodexSessionContext } from '../services/codexSessions';
import type { CodexSessionContextDetail, CodexSessionMessageItem, CodexSessionMessageUpdate, CodexSessionNewMessage, SaveCodexSessionContextRequest } from '../services/codexSessionState';
import { formatCachedDate } from '../services/intlCache';
import { useRuntimeCapabilities } from '../services/platform';
import { CodexActionDialog, toErrorMessage } from './CodexCatalogShared';

type Props = { sessionId: string; onBack: () => void; onSessionUpdated?: () => void };
type EditorNotice = { kind: 'success' | 'warning' | 'error'; message: string };
type MessageEditState = { content: string; isEditing: boolean; isDeleted: boolean };
type SessionMeta = { title: string; cwd: string; model: string; modelProvider: string; archived: boolean };
type RoleFilter = 'all' | 'user' | 'assistant' | 'tool' | 'reasoning';
type DraftMessage = { role: 'user' | 'assistant'; content: string };

const EMPTY_META: SessionMeta = { title: '', cwd: '', model: '', modelProvider: '', archived: false };
const META_FIELDS: ReadonlyArray<[Exclude<keyof SessionMeta, 'archived'>, MessageKey, MessageKey]> = [
  ['title', 'agents.sessions.context.sessionTitle', 'agents.sessions.untitled'],
  ['cwd', 'agents.sessions.context.workspace', 'agents.sessions.context.workspacePlaceholder'],
  ['model', 'agents.sessions.context.model', 'agents.sessions.context.modelPlaceholder'],
  ['modelProvider', 'agents.sessions.context.provider', 'agents.sessions.context.providerPlaceholder'],
];
const RoleIcon = ({ role, size = 13 }: { role: string; size?: number }) => { const Icon = role === 'user' ? User : role === 'assistant' ? Bot : role === 'reasoning' ? Brain : Wrench; return <Icon size={size} />; };
const CopyIcon = ({ copied, size = 13 }: { copied: boolean; size?: number }) => (copied ? <Check size={size} className="success-icon" /> : <Copy size={size} />);
const metaFromDetail = (d: CodexSessionContextDetail): SessionMeta => ({ title: d.title || '', cwd: d.cwd || '', model: d.model || '', modelProvider: d.modelProvider || '', archived: Boolean(d.archived) });
const formatBytes = (bytes: number): string => {
  if (bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB'];
  const i = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
  return `${(bytes / 1024 ** i).toFixed(i === 0 ? 0 : 1)} ${units[i]}`;
};

const MessageCard = memo(function MessageCard({
  msg, edit, locale, saving, copied, onCopy, onToggleEdit, onToggleDelete, onSetContent,
}: {
  msg: CodexSessionMessageItem; edit: MessageEditState; locale: string; saving: boolean; copied: boolean;
  onCopy: (text: string, key: string) => void; onToggleEdit: (line: number) => void;
  onToggleDelete: (msg: CodexSessionMessageItem) => void; onSetContent: (line: number, content: string) => void;
}) {
  const { t } = useI18n();
  const isModified = edit.content !== msg.content;
  const timeText = msg.timestamp && Number.isFinite(new Date(msg.timestamp).getTime()) ? formatCachedDate(locale, msg.timestamp) : msg.timestamp;
  return (
    <article className={`surface-section context-message-card ${msg.role} ${edit.isDeleted ? 'deleted' : ''} ${isModified ? 'modified' : ''}`}>
      <div className="message-card-header">
        <div className="message-role-badge"><RoleIcon role={msg.role} /><strong>{msg.role.toUpperCase()}</strong><span className="line-num">{t('agents.sessions.context.lineNumber', { line: msg.lineNumber + 1 })}</span></div>
        <div className="message-header-meta">
          {msg.timestamp ? <time title={msg.timestamp}><Clock size={12} />{timeText}</time> : null}
          {msg.model ? <span className="message-model-tag">{msg.model}</span> : null}
          {msg.signatureStripped ? <span className="message-signature-tag" title={t('agents.sessions.context.signatureStrippedNotice')}><ShieldAlert size={11} /><span>{t('agents.sessions.context.signatureStrippedBadge')}</span></span> : null}
          <div className="message-item-actions">
            <button type="button" className="icon-button quiet ghost tiny-button" onClick={() => onCopy(edit.content, `msg-${msg.lineNumber}`)} title={t('common.copy')}><CopyIcon copied={copied} /></button>
            {msg.role !== 'tool' ? <button type="button" className={`secondary-button compact-button ${edit.isEditing ? 'active' : ''}`} disabled={saving || edit.isDeleted} onClick={() => onToggleEdit(msg.lineNumber)}>{t('agents.sessions.context.editMessage')}</button> : null}
            <button type="button" className={`compact-button ${edit.isDeleted ? 'secondary-button' : 'danger-button'}`} disabled={saving} onClick={() => onToggleDelete(msg)}>
              {edit.isDeleted ? <><Undo size={13} /><span>{t('agents.sessions.context.restoreMessage')}</span></> : <><Trash2 size={13} /><span>{t('agents.sessions.context.deleteMessage')}</span></>}
            </button>
          </div>
        </div>
      </div>
      <div className="message-card-body">
        {edit.isDeleted ? <div className="message-deleted-placeholder"><span>{t('agents.sessions.context.pendingDeletion')}</span></div>
          : edit.isEditing && msg.role !== 'tool' ? <div className="message-editor-wrapper">
            {msg.role === 'reasoning' ? <Notice tone="warn" variant="text" icon={<ShieldAlert size={13} />}>{t('agents.sessions.context.reasoningEditNotice')}</Notice> : null}
            <textarea className="message-textarea" aria-label={t('agents.sessions.context.addMessageContent')} disabled={saving} value={edit.content} rows={Math.min(15, Math.max(3, edit.content.split('\n').length))} onChange={(e) => onSetContent(msg.lineNumber, e.target.value)} />
            <div className="message-editor-footer">{isModified ? <button type="button" className="link-button" disabled={saving} onClick={() => onSetContent(msg.lineNumber, msg.content)}>{t('agents.sessions.context.restoreOriginal')}</button> : null}</div>
          </div> : <div className="message-text-display"><pre>{edit.content}</pre></div>}
      </div>
    </article>
  );
});

export function CodexSessionContextEditor({ sessionId, onBack, onSessionUpdated }: Props) {
  const { locale, t } = useI18n();
  const capabilities = useRuntimeCapabilities();
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [opening, setOpening] = useState(false);
  const [detail, setDetail] = useState<CodexSessionContextDetail | null>(null);
  const [notice, setNotice] = useState<EditorNotice | null>(null);
  const [meta, setMeta] = useState<SessionMeta>(EMPTY_META);
  const [metaExpanded, setMetaExpanded] = useState(false);
  const [messageEdits, setMessageEdits] = useState<Record<number, MessageEditState>>({});
  const [newMessages, setNewMessages] = useState<CodexSessionNewMessage[]>([]);
  const [draftMsg, setDraftMsg] = useState<DraftMessage | null>(null);
  const [roleFilter, setRoleFilter] = useState<RoleFilter>('all');
  const [searchQuery, setSearchQuery] = useState('');
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [discardConfirmOpen, setDiscardConfirmOpen] = useState(false);

  const mountedRef = useRef(true);
  const pendingReadRef = useRef<{ sessionId: string; promise: Promise<CodexSessionContextDetail> } | null>(null);
  const savingRef = useRef(false);
  const translateRef = useRef(t);
  translateRef.current = t;
  const pendingNavigationRef = useRef<(() => void) | null>(null);
  useEffect(() => { mountedRef.current = true; return () => { mountedRef.current = false; }; }, []);

  const copyToClipboard = useCallback(async (text: string, key: string) => {
    try {
      await copyTextToClipboard(text);
      if (!mountedRef.current) return;
      setCopiedKey(key);
      setTimeout(() => { if (mountedRef.current) setCopiedKey((c) => (c === key ? null : c)); }, 2000);
    } catch { if (mountedRef.current) setNotice({ kind: 'error', message: translateRef.current('common.copyFailed') }); }
  }, []);

  const loadContext = useCallback(async (silent = false) => {
    if (!silent) { setLoading(true); setNotice(null); }
    const pending = pendingReadRef.current?.sessionId === sessionId ? pendingReadRef.current : { sessionId, promise: getCodexSessionContext({ request: { sessionId } }) };
    pendingReadRef.current = pending;
    try {
      const data = await pending.promise;
      if (!mountedRef.current || pendingReadRef.current !== pending) return;
      setDetail(data); setMeta(metaFromDetail(data));
      setMessageEdits(Object.fromEntries(data.messages.map((m) => [m.lineNumber, { content: m.content, isEditing: false, isDeleted: false }])));
      setNewMessages([]); setDraftMsg(null);
      return true;
    } catch (error) {
      if (mountedRef.current) setNotice({ kind: 'error', message: translateRef.current('agents.sessions.context.loadFailed', { error: toErrorMessage(error) }) });
      return false;
    } finally {
      if (pendingReadRef.current === pending) pendingReadRef.current = null;
      if (!silent && mountedRef.current) setLoading(false);
    }
  }, [sessionId]);
  useEffect(() => { void loadContext(); }, [loadContext]);

  const originalMeta = useMemo(() => (detail ? metaFromDetail(detail) : null), [detail]);
  const metadataDirty = useMemo(() => Boolean(originalMeta && (Object.keys(meta) as Array<keyof SessionMeta>).some((k) => meta[k] !== originalMeta[k])), [meta, originalMeta]);
  const messagesByLine = useMemo(() => new Map(detail?.messages.map((m) => [m.lineNumber, m])), [detail]);
  const structuredDirty = useMemo(() => Boolean(detail && (newMessages.length || draftMsg?.content.trim()
    || Object.entries(messageEdits).some(([l, e]) => { const o = messagesByLine.get(Number(l)); return !o || e.isDeleted || e.content !== o.content; }))),
    [detail, draftMsg, messageEdits, messagesByLine, newMessages]);
  const isDirty = metadataDirty || structuredDirty;

  useEffect(() => {
    const onNav = (e: Event) => {
      if (!isDirty && !savingRef.current) return;
      e.preventDefault();
      if (!savingRef.current) { pendingNavigationRef.current = (e as AppNavigationRequest).detail; setDiscardConfirmOpen(true); }
    };
    const onUnload = (e: BeforeUnloadEvent) => { if (isDirty || savingRef.current) { e.preventDefault(); e.returnValue = ''; } };
    window.addEventListener(APP_NAVIGATION_REQUEST_EVENT, onNav);
    window.addEventListener('beforeunload', onUnload);
    return () => { window.removeEventListener(APP_NAVIGATION_REQUEST_EVENT, onNav); window.removeEventListener('beforeunload', onUnload); };
  }, [isDirty]);

  const handleSave = useCallback(async () => {
    if (!detail || !originalMeta || !isDirty || loading || savingRef.current) return;
    savingRef.current = true; setSaving(true); setNotice(null);
    try {
      const payload: SaveCodexSessionContextRequest = { sessionId, expectedRolloutSha256: detail.rolloutSha256 || undefined };
      for (const [k] of META_FIELDS) if (meta[k] !== originalMeta[k]) payload[k] = meta[k];
      if (meta.archived !== originalMeta.archived) payload.archived = meta.archived;
      if (structuredDirty) {
        payload.messageUpdates = Object.entries(messageEdits).flatMap<CodexSessionMessageUpdate>(([lineStr, edit]) => {
          const lineNumber = Number(lineStr);
          const orig = messagesByLine.get(lineNumber);
          return !orig ? [] : edit.isDeleted ? [{ lineNumber, deleted: true }] : edit.content !== orig.content ? [{ lineNumber, content: edit.content }] : [];
        });
        const appended = draftMsg?.content.trim() ? [...newMessages, draftMsg] : newMessages;
        if (appended.length) payload.newMessages = appended;
      }
      const res = await saveCodexSessionContext({ request: payload });
      if (!mountedRef.current) return;
      const msg = [t('agents.sessions.context.saveSuccess'), res.backupPath ? t('agents.sessions.backupAt', { path: res.backupPath }) : ''].filter(Boolean).join(' ');
      onSessionUpdated?.();
      if (await loadContext(true)) setNotice({ kind: 'success', message: msg });
    } catch (error) {
      if (mountedRef.current) setNotice({ kind: 'error', message: t('agents.sessions.context.saveFailed', { error: toErrorMessage(error) }) });
    } finally { savingRef.current = false; if (mountedRef.current) setSaving(false); }
  }, [detail, draftMsg, isDirty, loadContext, loading, messageEdits, messagesByLine, meta, newMessages, onSessionUpdated, originalMeta, sessionId, structuredDirty, t]);

  const handleSaveRef = useRef(handleSave);
  handleSaveRef.current = handleSave;
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') { e.preventDefault(); void handleSaveRef.current(); }
      else if (e.key === 'Escape' && (discardConfirmOpen || draftMsg)) { e.preventDefault(); if (discardConfirmOpen) setDiscardConfirmOpen(false); else setDraftMsg(null); }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [discardConfirmOpen, draftMsg]);

  const patchEdit = useCallback((line: number, fn: (cur: MessageEditState) => MessageEditState) => {
    setMessageEdits((prev) => ({ ...prev, [line]: fn(prev[line] ?? { content: messagesByLine.get(line)?.content ?? '', isEditing: false, isDeleted: false }) }));
  }, [messagesByLine]);
  const toggleEdit = useCallback((line: number) => patchEdit(line, (c) => ({ ...c, isEditing: !c.isEditing })), [patchEdit]);
  const setContent = useCallback((line: number, content: string) => patchEdit(line, (c) => ({ ...c, content })), [patchEdit]);
  const toggleDelete = useCallback((msg: CodexSessionMessageItem) => {
    setMessageEdits((prev) => {
      const nextDeleted = !(prev[msg.lineNumber]?.isDeleted ?? false);
      const next = { ...prev };
      for (const m of detail?.messages ?? []) {
        if (m.lineNumber === msg.lineNumber || (msg.role === 'tool' && msg.callId && m.role === 'tool' && m.callId === msg.callId)) next[m.lineNumber] = { ...prev[m.lineNumber], isDeleted: nextDeleted };
      }
      return next;
    });
  }, [detail]);

  const handleExportJsonl = () => {
    if (!detail?.rawJsonl) return;
    const url = URL.createObjectURL(new Blob([detail.rawJsonl], { type: 'application/x-jsonlines;charset=utf-8' }));
    const a = Object.assign(document.createElement('a'), { href: url, download: `session-${sessionId}-${new Date().toISOString().slice(0, 10)}.jsonl` });
    document.body.appendChild(a); a.click(); document.body.removeChild(a); URL.revokeObjectURL(url);
  };
  const handleOpenRaw = async () => {
    setOpening(true);
    try { await openCodexSessionRollout({ request: { sessionId } }); }
    catch (error) { setNotice({ kind: 'error', message: t('agents.sessions.context.openFailed', { error: String(error) }) }); }
    finally { setOpening(false); }
  };

  const filteredMessages = useMemo(() => {
    if (!detail) return [];
    const q = searchQuery.trim().toLowerCase();
    return detail.messages.filter((m) => (roleFilter === 'all' || m.role === roleFilter)
      && (!q || (messageEdits[m.lineNumber]?.content ?? m.content).toLowerCase().includes(q) || m.role.toLowerCase().includes(q)));
  }, [detail, messageEdits, roleFilter, searchQuery]);

  const roleFilters: ReadonlyArray<[RoleFilter, MessageKey, typeof User | null, number | null]> = [
    ['all', 'agents.sessions.context.filterAll', null, null], ['user', 'agents.sessions.context.userRole', User, detail?.stats.userMessageCount ?? 0],
    ['assistant', 'agents.sessions.context.assistantRole', Bot, detail?.stats.assistantMessageCount ?? 0], ['reasoning', 'agents.sessions.context.reasoningRole', Brain, detail?.stats.reasoningCount ?? 0],
    ['tool', 'agents.sessions.context.toolRole', Wrench, detail?.stats.toolCount ?? 0],
  ];

  return (
    <div className="codex-session-context-editor">
      <header className="context-editor-header">
        <div className="context-editor-nav">
          <button type="button" className="secondary-button compact-button" disabled={saving} title={t('agents.sessions.context.backToList')}
            onClick={() => { if (savingRef.current) return; if (isDirty) { pendingNavigationRef.current = onBack; setDiscardConfirmOpen(true); } else onBack(); }}>
            <ArrowLeft size={15} /><span>{t('agents.sessions.context.backToList')}</span>
          </button>
          <div className="context-editor-title-group"><h1>{meta.title || t('agents.sessions.untitled')}</h1></div>
        </div>
        <div className="context-editor-actions">
          <button type="button" className="secondary-button compact-button" disabled={loading || saving || isDirty} onClick={() => void loadContext()} title={t('agents.sessions.context.reload')}><RefreshCw size={14} className={loading ? 'spin' : ''} /><span>{t('agents.sessions.context.reload')}</span></button>
          <button type="button" className={`primary-button compact-button ${isDirty ? 'highlight-save' : ''}`} disabled={loading || saving || !isDirty} onClick={() => void handleSave()}>{saving ? <LoaderCircle size={14} className="spin" /> : <Save size={14} />}<span>{t(saving ? 'agents.sessions.context.saving' : 'agents.sessions.context.saveChanges')}</span></button>
        </div>
      </header>
      <p className="context-edit-safety" role="note">{t('agents.sessions.context.editSafety')}</p>
      {notice ? <Notice tone={notice.kind === 'warning' ? 'warn' : notice.kind} className="codex-session-notice" bodyClassName="codex-session-notice-message" onDismiss={() => setNotice(null)} dismissLabel={t('common.close')}>{notice.message}</Notice> : null}

      <section className="surface-section context-meta-card">
        <button type="button" className="context-meta-head" onClick={() => setMetaExpanded((p) => !p)} aria-expanded={metaExpanded} aria-controls="context-metadata" aria-label={t('agents.sessions.context.toggleMetadata')}>
          <span className="context-meta-head-title"><Folder size={16} /><strong>{t('agents.sessions.context.metadata')}</strong></span>{metaExpanded ? <ChevronUp size={16} /> : <ChevronDown size={16} />}
        </button>
        {metaExpanded ? <div className="context-meta-body" id="context-metadata">
          <div className="context-editor-badges">
            <button type="button" className="context-badge context-id-badge" title={sessionId} aria-label={`${t('common.copy')}: ${sessionId}`} onClick={() => void copyToClipboard(sessionId, 'id')}><code>{sessionId}</code><CopyIcon copied={copiedKey === 'id'} size={12} /></button>
            <span className={`context-badge ${meta.archived ? 'archived' : 'active'}`}>{t(meta.archived ? 'agents.sessions.context.isArchived' : 'agents.sessions.context.isNotArchived')}</span>
            <small>{detail?.updatedAtMs ? (Number.isFinite(new Date(detail.updatedAtMs).getTime()) ? formatCachedDate(locale, detail.updatedAtMs) : String(detail.updatedAtMs)) : t('agents.sessions.noTime')}</small>
            {detail ? <small>{t('agents.sessions.context.fileSize')}: {formatBytes(detail.stats.fileSizeBytes)}</small> : null}
          </div>
          <div className="context-form-grid">
            {META_FIELDS.map(([k, lbl, ph]) => <label key={k} className="context-form-field"><span>{t(lbl)}</span><input type="text" value={meta[k]} disabled={loading || saving || !detail} placeholder={t(ph)} onChange={(e) => setMeta((c) => ({ ...c, [k]: e.target.value }))} /></label>)}
          </div>
          <div className="context-meta-paths">
            <div className="context-path-item"><span><FileText size={13} /> {t('agents.sessions.context.rolloutPath')}:</span><code>{detail?.rolloutPath || '—'}</code>{detail?.rolloutPath ? <button type="button" className="icon-button quiet ghost tiny-button" onClick={() => void copyToClipboard(detail.rolloutPath!, 'rollout')} title={t('common.copy')}><CopyIcon copied={copiedKey === 'rollout'} /></button> : null}</div>
            <div className="context-path-item"><span><Cpu size={13} /> {t('agents.sessions.context.dbPath')}:</span><code>{detail?.databasePath || '—'}</code></div>
            <label className="context-archived-checkbox"><Switch checked={meta.archived} disabled={loading || saving || !detail?.rolloutPath} onChange={(e) => setMeta((c) => ({ ...c, archived: e.target.checked }))} /><span>{t('agents.sessions.context.archived')}</span></label>
          </div>
          <div className="context-editor-actions">
            <button type="button" className="secondary-button compact-button" disabled={loading || saving || isDirty || !detail?.rawJsonlAvailable || !detail.rawJsonl} onClick={handleExportJsonl} title={t('agents.sessions.context.exportJsonl')}><Download size={14} /><span>{t('agents.sessions.context.exportJsonl')}</span></button>
            {capabilities.canOpenFileManager ? <button type="button" className="secondary-button compact-button" disabled={loading || saving || opening || isDirty || !detail?.rolloutPath} onClick={() => void handleOpenRaw()}><ExternalLink size={15} /><span>{t('agents.sessions.context.openRaw')}</span></button> : null}
          </div>
          <p className="context-edit-safety">{t('agents.sessions.context.externalEditNotice')}</p>
        </div> : null}
      </section>

      <section className="context-messages-section">
        <div className="context-filter-toolbar">
          <div className="context-role-filters">{roleFilters.map(([r, lbl, Icon, cnt]) => <button key={r} type="button" className={`filter-chip ${r} ${roleFilter === r ? 'active' : ''}`} onClick={() => setRoleFilter(r)}>{Icon ? <Icon size={13} /> : null}<span>{t(lbl)}{cnt !== null ? ` (${cnt})` : ''}</span></button>)}</div>
          <SearchInput containerClassName="context-search-box" size="compact" value={searchQuery} onChange={setSearchQuery} placeholder={t('agents.sessions.context.searchPlaceholder')} clearLabel={t('common.clear')} />
        </div>
        {loading ? <EmptyState variant="box" className="codex-session-empty" icon={<LoaderCircle size={22} className="spin" />}>{t('agents.sessions.loading')}</EmptyState> : (
          <div className="context-message-list">
            {!filteredMessages.length && !newMessages.length ? <EmptyState variant="box" className="codex-session-empty" icon={<FileText size={22} />}>{t('agents.sessions.context.emptyMessages')}</EmptyState> : null}
            {filteredMessages.map((msg) => <MessageCard key={msg.id} msg={msg} locale={locale} saving={saving} copied={copiedKey === `msg-${msg.lineNumber}`} edit={messageEdits[msg.lineNumber] ?? { content: msg.content, isEditing: false, isDeleted: false }} onCopy={copyToClipboard} onToggleEdit={toggleEdit} onToggleDelete={toggleDelete} onSetContent={setContent} />)}
            {newMessages.map((m, i) => <article key={`new-${i}`} className={`surface-section context-message-card ${m.role} new-item`}>
              <div className="message-card-header"><div className="message-role-badge"><RoleIcon role={m.role} /><strong>{m.role.toUpperCase()}</strong><span className="line-num">{t('agents.sessions.context.newMessageBadge')}</span></div><div className="message-item-actions"><button type="button" className="danger-button compact-button" disabled={saving} onClick={() => setNewMessages((p) => p.filter((_, idx) => idx !== i))}><Trash2 size={13} /><span>{t('common.delete')}</span></button></div></div>
              <div className="message-card-body"><pre>{m.content}</pre></div>
            </article>)}
            {draftMsg ? <div className="surface-section context-add-message-card">
              <div className="add-message-head"><strong>{t('agents.sessions.context.addMessage')}</strong><div className="add-message-role-select">{([['user', 'agents.sessions.context.userRole'], ['assistant', 'agents.sessions.context.assistantRole']] as const).map(([r, key]) => <button key={r} type="button" className={`role-select-chip ${draftMsg.role === r ? 'active' : ''}`} disabled={saving} onClick={() => setDraftMsg((d) => (d ? { ...d, role: r } : d))}><RoleIcon role={r} size={12} /><span>{t(key)}</span></button>)}</div></div>
              <textarea className="add-message-textarea" aria-label={t('agents.sessions.context.addMessageContent')} disabled={saving} placeholder={t('agents.sessions.context.addMessageContent')} value={draftMsg.content} rows={4} onChange={(e) => setDraftMsg((d) => (d ? { ...d, content: e.target.value } : d))} />
              <div className="add-message-actions">
                <button type="button" className="secondary-button compact-button" disabled={saving} onClick={() => setDraftMsg(null)}>{t('common.cancel')}</button>
                <button type="button" className="primary-button compact-button" disabled={saving || !draftMsg.content.trim()} onClick={() => { if (!draftMsg.content.trim()) return; setNewMessages((p) => [...p, draftMsg]); setDraftMsg(null); }}><Plus size={14} /><span>{t('agents.sessions.context.addMessage')}</span></button>
              </div>
            </div> : <button type="button" className="context-add-button" disabled={saving || !detail?.rolloutPath} onClick={() => setDraftMsg({ role: 'user', content: '' })}><Plus size={15} /><span>{t('agents.sessions.context.addMessage')}</span></button>}
          </div>
        )}
      </section>

      {discardConfirmOpen ? <CodexActionDialog alert className="codex-session-dialog" titleId="codex-session-context-discard-title" icon={<AlertCircle size={19} />} title={t('agents.sessions.context.discardTitle')} confirmLabel={t('agents.sessions.context.discard')} onClose={() => setDiscardConfirmOpen(false)} onConfirm={() => { setDiscardConfirmOpen(false); (pendingNavigationRef.current ?? onBack)(); }}><p>{t('agents.sessions.context.confirmDiscard')}</p></CodexActionDialog> : null}
    </div>
  );
}
